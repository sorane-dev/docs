// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! ICAO 9303 ePassport (MRTD) PACE (ECDH-GM-AES-CBC-CMAC) + BAC (3DES),
//! ISO 7816-4 Secure Messaging, DG1 / DG2 / DG11 / DG12 / DG14 / DG15,
//! and EF.SOD Passive Authentication.

use std::collections::BTreeMap;

use p256::{AffinePoint, ProjectivePoint, EncodedPoint, Scalar};
use p256::elliptic_curve::{Field, PrimeField, group::Group, sec1::{FromEncodedPoint, ToEncodedPoint}};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

mod bp512;

use ibis_doc_model::{
    PassportClaims, base64url_encode, sha256,
};
use x509_cert::Certificate;
use x509_cert::der::Decode;
use x509_cert::spki::AlgorithmIdentifierOwned;

use crate::csca::CscaStore;
use crate::passport_signature::{self, Hash};
use crate::jpki_card::{CardTransport, parse_ber_tlvs, read_binary_all, select_df, transmit_auto};
#[cfg(test)]
use ibis_doc_model::{p256_base_mul_uncompressed, p256_point_mul_uncompressed, p256_point_add_uncompressed};

pub const AID_EPASSPORT: [u8; 7] = [0xA0, 0x00, 0x00, 0x02, 0x47, 0x10, 0x01];

/// OID for PACE-ECDH-GM-AES-CBC-CMAC-128 (`0.4.0.127.0.7.2.2.4.2.2`).
pub const PACE_ECDH_GM_AES128_OID: [u8; 10] =
    [0x04, 0x00, 0x7F, 0x00, 0x07, 0x02, 0x02, 0x04, 0x02, 0x02];
/// OID for PACE-ECDH-GM-AES-CBC-CMAC-256 (`0.4.0.127.0.7.2.2.4.2.4`).
pub const PACE_ECDH_GM_AES256_OID: [u8; 10] =
    [0x04, 0x00, 0x7F, 0x00, 0x07, 0x02, 0x02, 0x04, 0x02, 0x04];
/// Standardized domain parameter ID for NIST P-256 (`secp256r1`, ICAO 9303-11).
pub const PACE_PARAM_ID_P256: u8 = 0x0C;

// ---------------------------------------------------------------------------
// Symmetric primitives for ICAO 9303 BAC and PACE
// ---------------------------------------------------------------------------

fn sha1(data: &[u8]) -> [u8; 20] {
    use sha1::Digest;
    sha1::Sha1::digest(data).into()
}

fn aes_encrypt_block(key: &[u8], block: [u8; 16]) -> [u8; 16] {
    use aes::cipher::{BlockEncrypt, KeyInit};
    let mut block = block.into();
    if key.len() == 16 {
        aes::Aes128::new_from_slice(key).unwrap().encrypt_block(&mut block);
    } else {
        aes::Aes256::new_from_slice(key).unwrap().encrypt_block(&mut block);
    }
    block.into()
}

fn aes_decrypt_block(key: &[u8], block: [u8; 16]) -> [u8; 16] {
    use aes::cipher::{BlockDecrypt, KeyInit};
    let mut block = block.into();
    if key.len() == 16 {
        aes::Aes128::new_from_slice(key).unwrap().decrypt_block(&mut block);
    } else {
        aes::Aes256::new_from_slice(key).unwrap().decrypt_block(&mut block);
    }
    block.into()
}

fn aes_cbc_encrypt(key: &[u8], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut prev = *iv;
    for chunk in data.chunks_exact(16) {
        let mut xored = [0u8; 16];
        for i in 0..16 {
            xored[i] = chunk[i] ^ prev[i];
        }
        let enc = aes_encrypt_block(key, xored);
        out.extend_from_slice(&enc);
        prev = enc;
    }
    out
}

fn aes_cbc_decrypt(key: &[u8], iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() % 16 != 0 {
        return Err("AES-CBC ciphertext length not a multiple of 16".into());
    }
    let mut out = Vec::with_capacity(data.len());
    let mut prev = *iv;
    for chunk in data.chunks_exact(16) {
        let c: [u8; 16] = chunk.try_into().unwrap();
        let dec = aes_decrypt_block(key, c);
        for i in 0..16 {
            out.push(dec[i] ^ prev[i]);
        }
        prev = c;
    }
    Ok(out)
}

fn aes_cmac(key: &[u8], data: &[u8]) -> [u8; 16] {
    use cmac::{Cmac, Mac};
    if key.len() == 16 {
        let mut mac = Cmac::<aes::Aes128>::new_from_slice(key).unwrap();
        mac.update(data);
        mac.finalize().into_bytes().into()
    } else {
        let mut mac = Cmac::<aes::Aes256>::new_from_slice(key).unwrap();
        mac.update(data);
        mac.finalize().into_bytes().into()
    }
}

// ---------------------------------------------------------------------------
// Minimal Pure-Rust DES & 3DES-CBC + ISO 9797-1 Alg 3 Retail MAC (for BAC)
// ---------------------------------------------------------------------------

#[rustfmt::skip]
const IP: [u8; 64] = [
    58,50,42,34,26,18,10,2,60,52,44,36,28,20,12,4,
    62,54,46,38,30,22,14,6,64,56,48,40,32,24,16,8,
    57,49,41,33,25,17,9,1,59,51,43,35,27,19,11,3,
    61,53,45,37,29,21,13,5,63,55,47,39,31,23,15,7,
];
#[rustfmt::skip]
const FP: [u8; 64] = [
    40,8,48,16,56,24,64,32,39,7,47,15,55,23,63,31,
    38,6,46,14,54,22,62,30,37,5,45,13,53,21,61,29,
    36,4,44,12,52,20,60,28,35,3,43,11,51,19,59,27,
    34,2,42,10,50,18,58,26,33,1,41,9,49,17,57,25,
];
#[rustfmt::skip]
const E_EXP: [u8; 48] = [
    32,1,2,3,4,5,4,5,6,7,8,9,8,9,10,11,12,13,12,13,14,15,16,17,
    16,17,18,19,20,21,20,21,22,23,24,25,24,25,26,27,28,29,28,29,30,31,32,1,
];
#[rustfmt::skip]
const P_PERM: [u8; 32] = [
    16,7,20,21,29,12,28,17,1,15,23,26,5,18,31,10,
    2,8,24,14,32,27,3,9,19,13,30,6,22,11,4,25,
];
#[rustfmt::skip]
const PC1: [u8; 56] = [
    57,49,41,33,25,17,9,1,58,50,42,34,26,18,
    10,2,59,51,43,35,27,19,11,3,60,52,44,36,
    63,55,47,39,31,23,15,7,62,54,46,38,30,22,
    14,6,61,53,45,37,29,21,13,5,28,20,12,4,
];
#[rustfmt::skip]
const PC2: [u8; 48] = [
    14,17,11,24,1,5,3,28,15,6,21,10,23,19,12,4,
    26,8,16,7,27,20,13,2,41,52,31,37,47,55,30,40,
    51,45,33,48,44,49,39,56,34,53,46,42,50,36,29,32,
];
const SHIFTS: [u8; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];
#[rustfmt::skip]
const SBOX: [[u8; 64]; 8] = [
    [14,4,13,1,2,15,11,8,3,10,6,12,5,9,0,7,0,15,7,4,14,2,13,1,10,6,12,11,9,5,3,8,4,1,14,8,13,6,2,11,15,12,9,7,3,10,5,0,15,12,8,2,4,9,1,7,5,11,3,14,10,0,6,13],
    [15,1,8,14,6,11,3,4,9,7,2,13,12,0,5,10,3,13,4,7,15,2,8,14,12,0,1,10,6,9,11,5,0,14,7,11,10,4,13,1,5,8,12,6,9,3,2,15,13,8,10,1,3,15,4,2,11,6,7,12,0,5,14,9],
    [10,0,9,14,6,3,15,5,1,13,12,7,11,4,2,8,13,7,0,9,3,4,6,10,2,8,5,14,12,11,15,1,13,6,4,9,8,15,3,0,11,1,2,12,5,10,14,7,1,10,13,0,6,9,8,7,4,15,14,3,11,5,2,12],
    [7,13,14,3,0,6,9,10,1,2,8,5,11,12,4,15,13,8,11,5,6,15,0,3,4,7,2,12,1,10,14,9,10,6,9,0,12,11,7,13,15,1,3,14,5,2,8,4,3,15,0,6,10,1,13,8,9,4,5,11,12,7,2,14],
    [2,12,4,1,7,10,11,6,8,5,3,15,13,0,14,9,14,11,2,12,4,7,13,1,5,0,15,10,3,9,8,6,4,2,1,11,10,13,7,8,15,9,12,5,6,3,0,14,11,8,12,7,1,14,2,13,6,15,0,9,10,4,5,3],
    [12,1,10,15,9,2,6,8,0,13,3,4,14,7,5,11,10,15,4,2,7,12,9,5,6,1,13,14,0,11,3,8,9,14,15,5,2,8,12,3,7,0,4,10,1,13,11,6,4,3,2,12,9,5,15,10,11,14,1,7,6,0,8,13],
    [4,11,2,14,15,0,8,13,3,12,9,7,5,10,6,1,13,0,11,7,4,9,1,10,14,3,5,12,2,15,8,6,1,4,11,13,12,3,7,14,10,15,6,8,0,5,9,2,6,11,13,8,1,4,10,7,9,5,0,15,14,2,3,12],
    [13,2,8,4,6,15,11,1,10,9,3,14,5,0,12,7,1,15,13,8,10,3,7,4,12,5,6,11,0,14,9,2,7,11,4,1,9,12,14,2,0,6,10,13,15,3,5,8,2,1,14,7,4,10,8,13,15,12,9,0,3,5,6,11],
];

fn permute64(val: u64, table: &[u8]) -> u64 {
    let mut out = 0u64;
    for (i, &pos) in table.iter().enumerate() {
        let bit = (val >> (64 - pos)) & 1;
        out |= bit << (table.len() - 1 - i);
    }
    out
}

fn des_subkeys(key: &[u8; 8]) -> [u64; 16] {
    let k = u64::from_be_bytes(*key);
    let cd = permute64(k, &PC1);
    let mut c = (cd >> 28) & 0x0FFFFFFF;
    let mut d = cd & 0x0FFFFFFF;
    let mut keys = [0u64; 16];
    for (round, &shift) in SHIFTS.iter().enumerate() {
        c = ((c << shift) | (c >> (28 - shift))) & 0x0FFFFFFF;
        d = ((d << shift) | (d >> (28 - shift))) & 0x0FFFFFFF;
        let combined = (c << 28) | d;
        let mut sk = 0u64;
        for (i, &pos) in PC2.iter().enumerate() {
            let bit = (combined >> (56 - pos)) & 1;
            sk |= bit << (47 - i);
        }
        keys[round] = sk;
    }
    keys
}

fn des_f(r: u32, sk: u64) -> u32 {
    let r64 = r as u64;
    let mut exp = 0u64;
    for (i, &pos) in E_EXP.iter().enumerate() {
        let bit = (r64 >> (32 - pos)) & 1;
        exp |= bit << (47 - i);
    }
    let x = exp ^ sk;
    let mut s_out = 0u32;
    for box_idx in 0..8 {
        let chunk = ((x >> (42 - box_idx * 6)) & 0x3F) as usize;
        let row = ((chunk & 0x20) >> 4) | (chunk & 0x01);
        let col = (chunk >> 1) & 0x0F;
        let val = SBOX[box_idx][row * 16 + col] as u32;
        s_out |= val << (28 - box_idx * 4);
    }
    let mut out = 0u32;
    for (i, &pos) in P_PERM.iter().enumerate() {
        let bit = (s_out >> (32 - pos)) & 1;
        out |= bit << (31 - i);
    }
    out
}

fn des_block(block: [u8; 8], key: &[u8; 8], encrypt: bool) -> [u8; 8] {
    let subkeys = des_subkeys(key);
    let ip = permute64(u64::from_be_bytes(block), &IP);
    let mut l = (ip >> 32) as u32;
    let mut r = ip as u32;
    for i in 0..16 {
        let sk = if encrypt { subkeys[i] } else { subkeys[15 - i] };
        let next_r = l ^ des_f(r, sk);
        l = r;
        r = next_r;
    }
    let pre_fp = ((r as u64) << 32) | (l as u64);
    permute64(pre_fp, &FP).to_be_bytes()
}

fn tdes_ede_block(block: [u8; 8], key16: &[u8; 16], encrypt: bool) -> [u8; 8] {
    let k1: [u8; 8] = key16[0..8].try_into().unwrap();
    let k2: [u8; 8] = key16[8..16].try_into().unwrap();
    if encrypt {
        let b1 = des_block(block, &k1, true);
        let b2 = des_block(b1, &k2, false);
        des_block(b2, &k1, true)
    } else {
        let b1 = des_block(block, &k1, false);
        let b2 = des_block(b1, &k2, true);
        des_block(b2, &k1, false)
    }
}

fn tdes_cbc_encrypt(key16: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut prev = [0u8; 8];
    for chunk in data.chunks_exact(8) {
        let mut xored = [0u8; 8];
        for i in 0..8 {
            xored[i] = chunk[i] ^ prev[i];
        }
        let enc = tdes_ede_block(xored, key16, true);
        out.extend_from_slice(&enc);
        prev = enc;
    }
    out
}

fn tdes_cbc_decrypt(key16: &[u8; 16], data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() % 8 != 0 {
        return Err("3DES-CBC ciphertext length not a multiple of 8".into());
    }
    let mut out = Vec::with_capacity(data.len());
    let mut prev = [0u8; 8];
    for chunk in data.chunks_exact(8) {
        let c: [u8; 8] = chunk.try_into().unwrap();
        let dec = tdes_ede_block(c, key16, false);
        for i in 0..8 {
            out.push(dec[i] ^ prev[i]);
        }
        prev = c;
    }
    Ok(out)
}

fn iso9797_pad_block(data: &[u8], block_size: usize) -> Vec<u8> {
    let mut padded = Vec::with_capacity(data.len() + block_size);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % block_size != 0 {
        padded.push(0x00);
    }
    padded
}

fn iso9797_unpad(data: &[u8]) -> Result<&[u8], String> {
    for i in (0..data.len()).rev() {
        match data[i] {
            0x00 => continue,
            0x80 => return Ok(&data[..i]),
            _ => return Err("Invalid ISO 9797-1 padding".into()),
        }
    }
    Err("Missing ISO 9797-1 padding".into())
}

/// ISO 9797-1 MAC Algorithm 3 (DES-CBC with K1, final block D_K2 then E_K1).
fn retail_mac(key16: &[u8; 16], data: &[u8]) -> [u8; 8] {
    let k1: [u8; 8] = key16[0..8].try_into().unwrap();
    let k2: [u8; 8] = key16[8..16].try_into().unwrap();
    let padded = iso9797_pad_block(data, 8);
    let mut state = [0u8; 8];
    for chunk in padded.chunks_exact(8) {
        for i in 0..8 {
            state[i] ^= chunk[i];
        }
        state = des_block(state, &k1, true);
    }
    let dec = des_block(state, &k2, false);
    des_block(dec, &k1, true)
}

// ---------------------------------------------------------------------------
// ICAO 9303 MRZ Helpers
// ---------------------------------------------------------------------------

/// Computes ICAO 9303 check digit over uppercase ASCII `0-9` / `A-Z` / `<`.
pub fn mrz_check_digit(field: &str) -> u8 {
    let weights = [7u32, 3, 1];
    let sum: u32 = field
        .bytes()
        .enumerate()
        .map(|(i, b)| {
            let v = match b {
                b'0'..=b'9' => (b - b'0') as u32,
                b'A'..=b'Z' => (b - b'A' + 10) as u32,
                _ => 0,
            };
            v * weights[i % 3]
        })
        .sum();
    b'0' + (sum % 10) as u8
}

/// Builds the 24-byte MRZ_information (`doc_num(9)+cd + dob(6)+cd + exp(6)+cd`) for BAC/PACE.
pub fn build_mrz_info(document_number: &str, birth_date_yymmdd: &str, expiry_yymmdd: &str) -> String {
    let mut doc = document_number.trim().to_ascii_uppercase();
    while doc.len() < 9 {
        doc.push('<');
    }
    if doc.len() > 9 {
        doc.truncate(9);
    }
    let doc_cd = mrz_check_digit(&doc) as char;
    let dob_cd = mrz_check_digit(birth_date_yymmdd) as char;
    let exp_cd = mrz_check_digit(expiry_yymmdd) as char;
    format!("{doc}{doc_cd}{birth_date_yymmdd}{dob_cd}{expiry_yymmdd}{exp_cd}")
}

fn adjust_des_parity(key: &mut [u8; 16]) {
    for b in key.iter_mut() {
        let ones = (*b & 0xFE).count_ones();
        *b = (*b & 0xFE) | if ones % 2 == 0 { 1 } else { 0 };
    }
}

fn derive_des_key_16(k_seed: &[u8; 16], counter: u32) -> [u8; 16] {
    let mut input = [0u8; 20];
    input[..16].copy_from_slice(k_seed);
    input[16..20].copy_from_slice(&counter.to_be_bytes());
    let hash = sha1(&input);
    let mut key: [u8; 16] = hash[..16].try_into().unwrap();
    adjust_des_parity(&mut key);
    key
}

// ---------------------------------------------------------------------------
// Secure Messaging Sessions (BAC 3DES & PACE AES-128/256)
// ---------------------------------------------------------------------------

/// Active ICAO 9303 BAC (3DES) Secure Messaging session.
pub struct BacSession {
    pub ks_enc: [u8; 16],
    pub ks_mac: [u8; 16],
    pub ssc: u64,
}

impl Drop for BacSession {
    fn drop(&mut self) {
        self.ks_enc.zeroize();
        self.ks_mac.zeroize();
    }
}

impl BacSession {
    pub fn establish(transport: &mut dyn CardTransport, mrz_info: &str) -> Result<Self, String> {
        let mrz_hash = sha1(mrz_info.as_bytes());
        let k_seed: [u8; 16] = mrz_hash[..16].try_into().unwrap();
        let k_enc = derive_des_key_16(&k_seed, 1);
        let k_mac = derive_des_key_16(&k_seed, 2);

        let ch_resp = transmit_auto(transport, &[0x00, 0x84, 0x00, 0x00, 0x08])?;
        if !ch_resp.is_ok() || ch_resp.data.len() != 8 {
            return Err(format!("BAC GET CHALLENGE failed: SW={:04X}", ch_resp.sw()));
        }
        let rnd_icc: [u8; 8] = ch_resp.data.try_into().unwrap();

        let random = Zeroizing::new(random_bytes::<24>()?);
        let (rnd_ifd, k_ifd): ([u8; 8], [u8; 16]) = (random[..8].try_into().unwrap(), random[8..].try_into().unwrap());
        let mut s = [0u8; 32];
        s[0..8].copy_from_slice(&rnd_ifd);
        s[8..16].copy_from_slice(&rnd_icc);
        s[16..32].copy_from_slice(&k_ifd);

        let e_ifd = tdes_cbc_encrypt(&k_enc, &s);
        let m_ifd = retail_mac(&k_mac, &e_ifd);

        let mut ext_auth = Vec::with_capacity(46);
        ext_auth.extend_from_slice(&[0x00, 0x82, 0x00, 0x00, 0x28]);
        ext_auth.extend_from_slice(&e_ifd);
        ext_auth.extend_from_slice(&m_ifd);
        ext_auth.push(0x28);

        let auth_resp = transmit_auto(transport, &ext_auth)?;
        if !auth_resp.is_ok() || auth_resp.data.len() != 40 {
            return Err(format!(
                "BAC EXTERNAL AUTHENTICATE failed: SW={:04X}",
                auth_resp.sw()
            ));
        }

        let e_icc = &auth_resp.data[0..32];
        let m_icc = &auth_resp.data[32..40];
        if !bool::from(retail_mac(&k_mac, e_icc).as_slice().ct_eq(m_icc)) {
            return Err("BAC response MAC mismatch".into());
        }
        let r = tdes_cbc_decrypt(&k_enc, e_icc)?;
        if r[0..8] != rnd_icc || r[8..16] != rnd_ifd {
            return Err("BAC mutual authentication challenge mismatch".into());
        }

        let mut k_seed_sess = [0u8; 16];
        for i in 0..16 {
            k_seed_sess[i] = k_ifd[i] ^ r[16 + i];
        }
        let ks_enc = derive_des_key_16(&k_seed_sess, 1);
        let ks_mac = derive_des_key_16(&k_seed_sess, 2);

        let mut ssc_bytes = [0u8; 8];
        ssc_bytes[0..4].copy_from_slice(&rnd_icc[4..8]);
        ssc_bytes[4..8].copy_from_slice(&rnd_ifd[4..8]);
        let ssc = u64::from_be_bytes(ssc_bytes);

        Ok(Self { ks_enc, ks_mac, ssc })
    }

    pub fn transmit_sm(
        &mut self,
        transport: &mut dyn CardTransport,
        cla: u8,
        ins: u8,
        p1: u8,
        p2: u8,
        data: Option<&[u8]>,
        le: Option<u8>,
    ) -> Result<(Vec<u8>, u16), String> {
        self.ssc = self.ssc.wrapping_add(1);
        let masked_cla = cla | 0x0C;
        let cmd_header = iso9797_pad_block(&[masked_cla, ins, p1, p2], 8);

        let mut mac_input = Vec::new();
        mac_input.extend_from_slice(&self.ssc.to_be_bytes());
        mac_input.extend_from_slice(&cmd_header);

        let mut body = Vec::new();
        if let Some(d) = data {
            let padded = iso9797_pad_block(d, 8);
            let enc = tdes_cbc_encrypt(&self.ks_enc, &padded);
            let mut do87 = Vec::with_capacity(3 + enc.len());
            do87.push(0x87);
            encode_ber_len(&mut do87, 1 + enc.len());
            do87.push(0x01);
            do87.extend_from_slice(&enc);
            mac_input.extend_from_slice(&do87);
            body.extend_from_slice(&do87);
        }
        if let Some(le_val) = le {
            let do97 = [0x97, 0x01, le_val];
            mac_input.extend_from_slice(&do97);
            body.extend_from_slice(&do97);
        }
        let mac = retail_mac(&self.ks_mac, &mac_input);
        body.push(0x8E);
        body.push(0x08);
        body.extend_from_slice(&mac);

        let mut apdu = Vec::with_capacity(6 + body.len());
        apdu.extend_from_slice(&[masked_cla, ins, p1, p2, body.len() as u8]);
        apdu.extend_from_slice(&body);
        apdu.push(0x00);

        let resp = transmit_auto(transport, &apdu)?;
        self.ssc = self.ssc.wrapping_add(1);

        let tlvs = parse_ber_tlvs(&resp.data);
        let do87_bytes = tlvs.iter().find(|t| t.tag == 0x87).map(|t| t.value);
        let do99_bytes = tlvs.iter().find(|t| t.tag == 0x99).map(|t| t.value);
        let do8e_bytes = tlvs.iter().find(|t| t.tag == 0x8E).map(|t| t.value);
        let mac_recv = do8e_bytes.ok_or_else(|| "SM response missing DO8E".to_string())?;

        let mut resp_mac_in = Vec::new();
        resp_mac_in.extend_from_slice(&self.ssc.to_be_bytes());
        for t in &tlvs {
            if t.tag == 0x87 || t.tag == 0x99 {
                resp_mac_in.push(t.tag as u8);
                encode_ber_len(&mut resp_mac_in, t.value.len());
                resp_mac_in.extend_from_slice(t.value);
            }
        }
        if !bool::from(retail_mac(&self.ks_mac, &resp_mac_in).as_slice().ct_eq(mac_recv)) {
            return Err("SM response MAC verification failed".into());
        }

        let inner_sw = do99_bytes
            .filter(|v| v.len() == 2)
            .map(|v| ((v[0] as u16) << 8) | (v[1] as u16))
            .ok_or("Secure Messaging response missing authenticated DO99")?;

        let plain = if let Some(enc_val) = do87_bytes {
            if enc_val.is_empty() || enc_val[0] != 0x01 {
                return Err("SM DO87 invalid padding indicator".into());
            }
            let dec = tdes_cbc_decrypt(&self.ks_enc, &enc_val[1..])?;
            iso9797_unpad(&dec)?.to_vec()
        } else {
            Vec::new()
        };

        Ok((plain, inner_sw))
    }
}

/// Active ICAO 9303 PACE AES-128 / AES-256 Secure Messaging session.
pub struct AesSecureMessaging {
    pub k_enc: Vec<u8>,
    pub k_mac: Vec<u8>,
    pub ssc: u128,
}

impl Drop for AesSecureMessaging {
    fn drop(&mut self) {
        self.k_enc.zeroize();
        self.k_mac.zeroize();
    }
}

impl AesSecureMessaging {
    pub fn new(k_enc: Vec<u8>, k_mac: Vec<u8>) -> Result<Self, String> {
        if (k_enc.len() != 16 && k_enc.len() != 32) || k_enc.len() != k_mac.len() {
            return Err("AES SM keys must be 16 or 32 bytes".into());
        }
        Ok(Self {
            k_enc,
            k_mac,
            ssc: 0,
        })
    }

    fn iv(&self) -> [u8; 16] {
        aes_encrypt_block(&self.k_enc, self.ssc.to_be_bytes())
    }

    pub fn transmit_sm(
        &mut self,
        transport: &mut dyn CardTransport,
        cla: u8,
        ins: u8,
        p1: u8,
        p2: u8,
        data: Option<&[u8]>,
        le: Option<u8>,
    ) -> Result<(Vec<u8>, u16), String> {
        self.ssc = self.ssc.wrapping_add(1);
        let masked_cla = cla | 0x0C;
        let cmd_header = iso9797_pad_block(&[masked_cla, ins, p1, p2], 16);

        let mut mac_data = Vec::new();
        mac_data.extend_from_slice(&cmd_header);

        let mut body = Vec::new();
        if let Some(d) = data {
            let padded = iso9797_pad_block(d, 16);
            let enc = aes_cbc_encrypt(&self.k_enc, &self.iv(), &padded);
            let mut do87 = Vec::with_capacity(3 + enc.len());
            do87.push(0x87);
            encode_ber_len(&mut do87, 1 + enc.len());
            do87.push(0x01);
            do87.extend_from_slice(&enc);
            mac_data.extend_from_slice(&do87);
            body.extend_from_slice(&do87);
        }
        if let Some(le_val) = le {
            let do97 = [0x97, 0x01, le_val];
            mac_data.extend_from_slice(&do97);
            body.extend_from_slice(&do97);
        }

        let mac_in = {
            let mut v = Vec::with_capacity(16 + mac_data.len() + 16);
            v.extend_from_slice(&self.ssc.to_be_bytes());
            v.extend_from_slice(&mac_data);
            iso9797_pad_block(&v, 16)
        };
        let mac_full = aes_cmac(&self.k_mac, &mac_in);
        body.push(0x8E);
        body.push(0x08);
        body.extend_from_slice(&mac_full[..8]);

        let mut apdu = Vec::with_capacity(6 + body.len());
        apdu.extend_from_slice(&[masked_cla, ins, p1, p2, body.len() as u8]);
        apdu.extend_from_slice(&body);
        apdu.push(0x00);

        let resp = transmit_auto(transport, &apdu)?;
        self.ssc = self.ssc.wrapping_add(1);

        let tlvs = parse_ber_tlvs(&resp.data);
        let do87_bytes = tlvs.iter().find(|t| t.tag == 0x87).map(|t| t.value);
        let do99_bytes = tlvs.iter().find(|t| t.tag == 0x99).map(|t| t.value);
        let do8e_bytes = tlvs.iter().find(|t| t.tag == 0x8E).map(|t| t.value);
        let mac_recv = do8e_bytes.ok_or_else(|| "AES SM response missing DO8E".to_string())?;

        let mut resp_mac_in = Vec::new();
        resp_mac_in.extend_from_slice(&self.ssc.to_be_bytes());
        for t in &tlvs {
            if t.tag == 0x87 || t.tag == 0x99 {
                resp_mac_in.push(t.tag as u8);
                encode_ber_len(&mut resp_mac_in, t.value.len());
                resp_mac_in.extend_from_slice(t.value);
            }
        }
        let expected_mac = aes_cmac(&self.k_mac, &iso9797_pad_block(&resp_mac_in, 16));
        if !bool::from(expected_mac[..8].ct_eq(mac_recv)) {
            return Err("AES SM response MAC verification failed".into());
        }

        let inner_sw = do99_bytes
            .filter(|v| v.len() == 2)
            .map(|v| ((v[0] as u16) << 8) | (v[1] as u16))
            .ok_or("Secure Messaging response missing authenticated DO99")?;

        let plain = if let Some(enc_val) = do87_bytes {
            if enc_val.is_empty() || enc_val[0] != 0x01 {
                return Err("AES SM DO87 invalid padding indicator".into());
            }
            let dec = aes_cbc_decrypt(&self.k_enc, &self.iv(), &enc_val[1..])?;
            iso9797_unpad(&dec)?.to_vec()
        } else {
            Vec::new()
        };

        Ok((plain, inner_sw))
    }
}

/// Unified Secure Messaging session (PACE AES or BAC 3DES).
pub enum SecureSession {
    Pace(AesSecureMessaging),
    Bac(BacSession),
}

impl SecureSession {
    pub fn transmit_sm(
        &mut self,
        transport: &mut dyn CardTransport,
        cla: u8,
        ins: u8,
        p1: u8,
        p2: u8,
        data: Option<&[u8]>,
        le: Option<u8>,
    ) -> Result<(Vec<u8>, u16), String> {
        match self {
            Self::Pace(s) => s.transmit_sm(transport, cla, ins, p1, p2, data, le),
            Self::Bac(s) => s.transmit_sm(transport, cla, ins, p1, p2, data, le),
        }
    }

    pub fn read_ef(
        &mut self,
        transport: &mut dyn CardTransport,
        fid: [u8; 2],
        max_bytes: usize,
    ) -> Result<Vec<u8>, String> {
        let (_, sw) = self.transmit_sm(transport, 0x00, 0xA4, 0x02, 0x0C, Some(&fid), None)?;
        if sw != 0x9000 {
            return Err(format!(
                "SM SELECT EF {:02X}{:02X} failed: SW={sw:04X}",
                fid[0], fid[1]
            ));
        }
        let mut out = Vec::new();
        let mut offset = 0usize;
        while offset < max_bytes {
            let p1 = ((offset >> 8) & 0x7F) as u8;
            let p2 = (offset & 0xFF) as u8;
            let chunk = (max_bytes - offset).min(200);
            let (plain, rsw) =
                self.transmit_sm(transport, 0x00, 0xB0, p1, p2, None, Some(chunk as u8))?;
            if rsw == 0x9000 || rsw == 0x6282 {
                if plain.is_empty() {
                    break;
                }
                out.extend_from_slice(&plain);
                offset += plain.len();
                if rsw == 0x6282 || plain.len() < chunk {
                    break;
                }
            } else if rsw == 0x6B00 {
                break;
            } else {
                return Err(format!("SM READ BINARY failed: SW={rsw:04X}"));
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// PACE-ECDH-GM-AES-CBC-CMAC (NIST P-256)
// ---------------------------------------------------------------------------

fn pace_kdf(k_pi: &[u8], counter: u32, key_len: usize) -> Vec<u8> {
    let mut input = Zeroizing::new(Vec::with_capacity(k_pi.len() + 4));
    input.extend_from_slice(k_pi);
    input.extend_from_slice(&counter.to_be_bytes());
    if key_len == 16 {
        sha1(&input)[..16].to_vec()
    } else {
        sha256(&input)[..key_len].to_vec()
    }
}

fn pace_ga_apdu(tag: u8, value: &[u8], last_round: bool) -> Vec<u8> {
    let cla = if last_round { 0x00 } else { 0x10 };
    let mut inner = Vec::new();
    if !value.is_empty() {
        inner.push(tag);
        encode_ber_len(&mut inner, value.len());
        inner.extend_from_slice(value);
    }
    let mut outer = vec![0x7C];
    encode_ber_len(&mut outer, inner.len());
    outer.extend_from_slice(&inner);

    let mut apdu = Vec::with_capacity(6 + outer.len());
    apdu.extend_from_slice(&[cla, 0x86, 0x00, 0x00, outer.len() as u8]);
    apdu.extend_from_slice(&outer);
    apdu.push(0x00);
    apdu
}

fn unwrap_pace_ga(data: &[u8]) -> Result<Vec<u8>, String> {
    let tlvs = parse_ber_tlvs(data);
    tlvs.into_iter()
        .find(|t| t.tag == 0x7C)
        .map(|t| t.value.to_vec())
        .ok_or_else(|| "PACE GA response missing tag 7C".into())
}

#[derive(Clone, Copy)]
enum PaceCurve {
    P256,
    Brainpool512,
}

impl PaceCurve {
    fn parameter_id(self) -> u8 {
        match self { Self::P256 => PACE_PARAM_ID_P256, Self::Brainpool512 => 0x0F }
    }

    fn random_scalar(self) -> Result<Zeroizing<Vec<u8>>, String> {
        loop {
            match self {
                Self::P256 => {
                    let bytes = Zeroizing::new(random_bytes::<32>()?);
                    if let Some(scalar) = Option::<Scalar>::from(Scalar::from_repr((*bytes).into()))
                        && !bool::from(scalar.is_zero())
                    {
                        return Ok(Zeroizing::new(bytes.to_vec()));
                    }
                }
                Self::Brainpool512 => {
                    let bytes = Zeroizing::new(random_bytes::<64>()?);
                    if bp512::scalar_in_range(&bytes) {
                        return Ok(Zeroizing::new(bytes.to_vec()));
                    }
                }
            }
        }
    }

    fn multiply(self, scalar: &[u8], point: Option<&[u8]>) -> Result<Vec<u8>, String> {
        match self {
            Self::P256 => {
                let bytes = Zeroizing::new(pad_scalar::<32>(scalar)?);
                let scalar = Option::<Scalar>::from(Scalar::from_repr((*bytes).into())).ok_or("Invalid PACE scalar")?;
                let point = match point {
                    Some(bytes) => ProjectivePoint::from(decode_p256(bytes)?),
                    None => ProjectivePoint::GENERATOR,
                };
                encode_p256(point * scalar)
            }
            Self::Brainpool512 => {
                let bytes = Zeroizing::new(pad_scalar::<64>(scalar)?);
                let point = match point {
                    Some(point) => bp512::scalar_mul_ct(&bytes, &decode_bp512(point)?),
                    None => bp512::base_point_mul_ct(&bytes),
                };
                encode_bp512(point)
            }
        }
    }

    fn add(self, left: &[u8], right: &[u8]) -> Result<Vec<u8>, String> {
        match self {
            Self::P256 => encode_p256(ProjectivePoint::from(decode_p256(left)?) + decode_p256(right)?),
            Self::Brainpool512 => encode_bp512(bp512::point_add_ct(&decode_bp512(left)?, &decode_bp512(right)?)),
        }
    }
}

fn pad_scalar<const N: usize>(bytes: &[u8]) -> Result<[u8; N], String> {
    let mut padded = [0; N];
    let offset = N.checked_sub(bytes.len()).ok_or("Invalid PACE scalar length")?;
    padded[offset..].copy_from_slice(bytes);
    Ok(padded)
}

fn decode_p256(bytes: &[u8]) -> Result<AffinePoint, String> {
    let point = EncodedPoint::from_bytes(bytes).map_err(|_| "Invalid PACE P-256 point")?;
    if bytes.len() != 65 {
        return Err("Expected an uncompressed PACE P-256 point".into());
    }
    Option::<AffinePoint>::from(AffinePoint::from_encoded_point(&point))
        .ok_or_else(|| "PACE P-256 point is off curve".into())
}

fn encode_p256(point: ProjectivePoint) -> Result<Vec<u8>, String> {
    if bool::from(point.is_identity()) {
        return Err("PACE P-256 result is the identity".into());
    }
    Ok(point.to_affine().to_encoded_point(false).as_bytes().to_vec())
}

fn decode_bp512(bytes: &[u8]) -> Result<bp512::AffinePoint, String> {
    bp512::AffinePoint::from_uncompressed(bytes).ok_or_else(|| "Invalid PACE brainpoolP512r1 point".into())
}

fn encode_bp512(point: bp512::AffinePoint) -> Result<Vec<u8>, String> {
    if point.is_identity() {
        return Err("PACE brainpoolP512r1 result is the identity".into());
    }
    Ok(point.to_uncompressed().to_vec())
}

fn perform_pace_with_oid(
    transport: &mut dyn CardTransport,
    mrz_info: &str,
    oid: &[u8; 10],
    key_len: usize,
    curve: PaceCurve,
) -> Result<AesSecureMessaging, String> {
    let mut mse_data = vec![0x80, oid.len() as u8];
    mse_data.extend_from_slice(oid);
    mse_data.extend_from_slice(&[0x83, 0x01, 0x01, 0x84, 0x01, curve.parameter_id()]);
    let mut mse_apdu = vec![0x00, 0x22, 0xC1, 0xA4, mse_data.len() as u8];
    mse_apdu.extend_from_slice(&mse_data);
    crate::jpki_card::check_sw(&transmit_auto(transport, &mse_apdu)?, "PACE MSE:Set AT")?;

    fn exchange(transport: &mut dyn CardTransport, command: u8, value: &[u8], expected: u32) -> Result<Vec<u8>, String> {
        let response = transmit_auto(transport, &pace_ga_apdu(command, value, command == 0x85))?;
        crate::jpki_card::check_sw(&response, "PACE GENERAL AUTHENTICATE")?;
        let inner = unwrap_pace_ga(&response.data)?;
        parse_ber_tlvs(&inner).into_iter().find(|item| item.tag == expected)
            .map(|item| item.value.to_vec()).ok_or_else(|| format!("PACE GA response missing tag {expected:02X}"))
    }

    let mrz_hash = Zeroizing::new(sha1(mrz_info.as_bytes()));
    let password_key = Zeroizing::new(pace_kdf(&*mrz_hash, 3, key_len));
    let encrypted_nonce = exchange(transport, 0x80, &[], 0x80)?;
    if encrypted_nonce.len() != 16 {
        return Err("Invalid PACE nonce length".into());
    }
    let nonce = Zeroizing::new(aes_cbc_decrypt(&password_key, &[0; 16], &encrypted_nonce)?);

    let mapping_secret = curve.random_scalar()?;
    let mapping_key = curve.multiply(&mapping_secret, None)?;
    let card_mapping_key = exchange(transport, 0x81, &mapping_key, 0x82)?;
    let mapped = Zeroizing::new(curve.multiply(&mapping_secret, Some(&card_mapping_key))?);
    let nonce_point = Zeroizing::new(curve.multiply(&nonce, None)?);
    let generator = Zeroizing::new(curve.add(&mapped, &nonce_point)?);

    let private_key = curve.random_scalar()?;
    let pcd2_pub = curve.multiply(&private_key, Some(&generator))?;
    let picc2_pub = exchange(transport, 0x83, &pcd2_pub, 0x84)?;
    if pcd2_pub == picc2_pub {
        return Err("PACE card returned the terminal's public key".into());
    }
    let shared = Zeroizing::new(curve.multiply(&private_key, Some(&picc2_pub))?);
    let z = &shared[1..1 + (shared.len() - 1) / 2];
    let k_enc = Zeroizing::new(pace_kdf(z, 1, key_len));
    let k_mac = Zeroizing::new(pace_kdf(z, 2, key_len));

    // 5. Round 4: Mutual authentication tokens (AES-CMAC over 7F49 public key TLV)
    let t_pcd_input = pace_auth_token_input(oid, &picc2_pub);
    let t_pcd = &aes_cmac(&k_mac, &t_pcd_input)[..8];
    let t_picc_input = pace_auth_token_input(oid, &pcd2_pub);
    let t_picc_exp = &aes_cmac(&k_mac, &t_picc_input)[..8];

    let t_picc = exchange(transport, 0x85, t_pcd, 0x86)?;
    if !bool::from(t_picc.as_slice().ct_eq(t_picc_exp)) {
        return Err("PACE mutual authentication token mismatch".into());
    }
    AesSecureMessaging::new(k_enc.to_vec(), k_mac.to_vec())
}

fn pace_auth_token_input(oid: &[u8], pub_point: &[u8]) -> Vec<u8> {
    let mut inner = Vec::with_capacity(4 + oid.len() + pub_point.len());
    inner.push(0x06);
    inner.push(oid.len() as u8);
    inner.extend_from_slice(oid);
    inner.push(0x86);
    encode_ber_len(&mut inner, pub_point.len());
    inner.extend_from_slice(pub_point);

    let mut out = vec![0x7F, 0x49];
    encode_ber_len(&mut out, inner.len());
    out.extend_from_slice(&inner);
    out
}

// EF.CardAccess is in the MF. Distinguish a missing file on legacy cards
// from a read error on a passport that advertises PACE.
fn card_access(transport: &mut dyn CardTransport) -> Result<Option<Vec<u8>>, String> {
    let _ = transmit_auto(transport, &[0, 0xA4, 0, 0x0C, 2, 0x3F, 0])?;
    let response = transmit_auto(transport, &[0, 0xA4, 2, 0x0C, 2, 0x01, 0x1C])?;
    if matches!(response.sw(), 0x6A82 | 0x6D00) {
        return Ok(None);
    }
    crate::jpki_card::check_sw(&response, "SELECT EF.CardAccess")?;
    let raw = read_binary_all(transport, 4096)?;
    if raw.is_empty() {
        return Err("EF.CardAccess is empty".into());
    }
    Ok(Some(raw))
}

fn pace_suite(card_access: &[u8]) -> Result<Option<(&'static [u8; 10], usize, PaceCurve)>, String> {
    let mut advertised = false;
    let mut suites = Vec::new();
    let top = parse_ber_tlvs(card_access);
    let [set] = top.as_slice() else { return Err("Invalid CardAccess SecurityInfos".into()) };
    if set.tag != 0x31 {
        return Err("Invalid CardAccess SecurityInfos tag".into());
    }
    for info in parse_ber_tlvs(set.value).into_iter().filter(|item| item.tag == 0x30) {
        let fields = parse_ber_tlvs(info.value);
        let Some(oid) = fields.first().filter(|item| item.tag == 0x06) else { continue };
        if !oid.value.starts_with(&PACE_ECDH_GM_AES128_OID[..8]) {
            continue;
        }
        advertised = true;
        let [_, version, parameter] = fields.as_slice() else { continue };
        if version.tag != 2 || version.value != [2] || parameter.tag != 2 {
            continue;
        }
        let curve = match parameter.value {
            [PACE_PARAM_ID_P256] => PaceCurve::P256,
            [0x0F] => PaceCurve::Brainpool512,
            _ => continue,
        };
        let (oid, bytes) = match oid.value {
            value if value == PACE_ECDH_GM_AES256_OID => (&PACE_ECDH_GM_AES256_OID, 32),
            value if value == PACE_ECDH_GM_AES128_OID => (&PACE_ECDH_GM_AES128_OID, 16),
            _ => continue,
        };
        suites.push((oid, bytes, curve));
    }
    let best = suites.into_iter().max_by_key(|(_, bytes, curve)| (*bytes, curve.parameter_id()));
    if advertised && best.is_none() {
        return Err("The passport advertises PACE without a supported cipher and curve".into());
    }
    Ok(best)
}

/// Opens PACE using the strongest supported ECDH-GM suite in EF.CardAccess.
pub fn establish_pace(
    transport: &mut dyn CardTransport,
    mrz_info: &str,
) -> Result<AesSecureMessaging, String> {
    let access = card_access(transport)?.ok_or("This passport has no EF.CardAccess")?;
    let (oid, key_len, curve) = pace_suite(&access)?.ok_or("This passport does not advertise PACE")?;
    perform_pace_with_oid(transport, mrz_info, oid, key_len, curve)
}

// ---------------------------------------------------------------------------
// Data Group Parsers (DG1, DG2, DG11, DG12) & EF.SOD Passive Authentication
// ---------------------------------------------------------------------------

/// Parses ICAO 9303 `EF.DG1` (TD3 88-char MRZ) into `PassportClaims`.
pub fn parse_passport_dg1(claims: &mut PassportClaims, dg1: &[u8]) {
    let mrz_bytes = parse_ber_tlvs(dg1)
        .into_iter()
        .find(|t| t.tag == 0x61)
        .and_then(|t| {
            parse_ber_tlvs(t.value)
                .into_iter()
                .find(|inner| inner.tag == 0x5F1F)
                .map(|inner| inner.value)
        })
        .unwrap_or(dg1);

    let mrz = String::from_utf8_lossy(mrz_bytes).trim().to_string();
    claims.mrz_raw = Some(mrz.clone());
    // The MRZ is ASCII (A-Z, 0-9, `<`); the fields are cut by byte offsets, so other text (a character of several
    // bytes across an offset) is not read as an MRZ. Line breaks, if any, are not part of the fields.
    let mrz: String = mrz.chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
    if !mrz.is_ascii() {
        return;
    }
    let field = |text: &str| text.trim_end_matches('<').to_string();
    let (line1, line2, names) = match mrz.len() {
        // TD3 (passport book): 2 lines of 44; the name is on the first line after the issuing state.
        88 => (&mrz[0..44], &mrz[44..88], &mrz[5..44]),
        // TD2: 2 lines of 36, the same layout as TD3 with a shorter name.
        72 => (&mrz[0..36], &mrz[36..72], &mrz[5..36]),
        // TD1 (card: ID-card passport, residence card): 3 lines of 30, the name on the third.
        90 => {
            let (line1, line2, line3) = (&mrz[0..30], &mrz[30..60], &mrz[60..90]);
            claims.document_code = Some(field(&line1[0..2]));
            claims.issuing_state = Some(field(&line1[2..5]));
            // A number longer than 9 characters goes on in the optional data (a `<` in place of its check digit),
            // up to its own check digit before the first filler.
            let number = if &line1[14..15] == "<" && !line1[15..].starts_with('<') {
                let rest = &line1[15..];
                let extended = &rest[..rest.find('<').unwrap_or(rest.len())];
                format!("{}{}", &line1[5..14], &extended[..extended.len() - 1])
            } else {
                field(&line1[5..14])
            };
            claims.document_number = Some(number);
            claims.birth_date = Some(line2[0..6].to_string());
            claims.gender = Some(line2[7..8].to_string());
            claims.expiry_date = Some(line2[8..14].to_string());
            claims.nationality = Some(field(&line2[15..18]));
            set_mrz_names(claims, line3);
            return;
        }
        _ => return,
    };
    claims.document_code = Some(field(&line1[0..2]));
    claims.issuing_state = Some(field(&line1[2..5]));
    set_mrz_names(claims, names);
    claims.document_number = Some(field(&line2[0..9]));
    claims.nationality = Some(field(&line2[10..13]));
    claims.birth_date = Some(line2[13..19].to_string());
    claims.gender = Some(line2[20..21].to_string());
    claims.expiry_date = Some(line2[21..27].to_string());
}

/// The surname and the given names of an MRZ name field (`SURNAME<<GIVEN<NAMES<<<`).
fn set_mrz_names(claims: &mut PassportClaims, names: &str) {
    let mut parts = names.splitn(2, "<<");
    let surname = parts.next().unwrap_or("").replace('<', " ").trim().to_string();
    let given = parts.next().unwrap_or("").replace('<', " ").trim().to_string();
    if !surname.is_empty() {
        claims.surname = Some(surname);
    }
    if !given.is_empty() {
        claims.given_names = Some(given);
    }
}

/// Extracts face image bytes (JPEG / JPEG2000) from `EF.DG2`.
pub fn extract_dg2_face_photo(dg2: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    for i in 0..dg2.len().saturating_sub(4) {
        if dg2[i..].starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Some((dg2[i..].to_vec(), "image/jpeg"));
        }
        if dg2[i..].starts_with(&[0x00, 0x00, 0x00, 0x0C, 0x6A, 0x50])
            || dg2[i..].starts_with(&[0xFF, 0x4F, 0xFF, 0x51])
        {
            return Some((dg2[i..].to_vec(), "image/jp2"));
        }
    }
    None
}

/// Parses ICAO 9303 `EF.DG11` (Additional Personal Details: `5F11`, `53`).
pub fn parse_passport_dg11(claims: &mut PassportClaims, dg11: &[u8]) {
    fn scan(bytes: &[u8], claims: &mut PassportClaims) {
        for t in parse_ber_tlvs(bytes) {
            match t.tag {
                0x5F11 => {
                    let s = String::from_utf8_lossy(t.value).replace('<', " ").trim().to_string();
                    if !s.is_empty() {
                        claims.birth_place = Some(s);
                    }
                }
                0x53 => {
                    let s = String::from_utf8_lossy(t.value)
                        .trim_end_matches('<')
                        .trim()
                        .to_string();
                    if !s.is_empty() {
                        claims.personal_number = Some(s);
                    }
                }
                0x6B => scan(t.value, claims),
                _ => {}
            }
        }
    }
    scan(dg11, claims);
}

/// Parses ICAO 9303 `EF.DG12` (Additional Document Details: `5F26`, `5F19`).
pub fn parse_passport_dg12(claims: &mut PassportClaims, dg12: &[u8]) {
    fn scan(bytes: &[u8], claims: &mut PassportClaims) {
        for t in parse_ber_tlvs(bytes) {
            match t.tag {
                0x5F26 => {
                    let s = String::from_utf8_lossy(t.value).trim().to_string();
                    if !s.is_empty() {
                        claims.issue_date = Some(s);
                    }
                }
                0x5F19 => {
                    let s = String::from_utf8_lossy(t.value).replace('<', " ").trim().to_string();
                    if !s.is_empty() {
                        claims.issuing_authority = Some(s);
                    }
                }
                0x6C => scan(t.value, claims),
                _ => {}
            }
        }
    }
    scan(dg12, claims);
}

/// Parsed `EF.SOD` (CMS `SignedData` + `LDSSecurityObject`) for Passive Authentication.
#[derive(Clone, Debug, Default)]
pub struct ParsedSod {
    pub hash_algorithm: String,
    pub dg_hashes: BTreeMap<u8, Vec<u8>>,
    pub ds_certificate: Option<Vec<u8>>,
    pub signed_attrs_set_der: Option<Vec<u8>>,
    pub signature: Option<Vec<u8>>,
    /// The signed content (the DER `LDSSecurityObject` in `eContent`), which holds `dg_hashes`.
    pub encap_content: Option<Vec<u8>>,
    /// The `messageDigest` signed attribute: the hash of `encap_content` that the signature covers.
    pub message_digest: Option<Vec<u8>>,
    /// The signer info's `digestAlgorithm` (DER `AlgorithmIdentifier`): the hash of `messageDigest` and of the signed
    /// attributes. Absent: SHA-256.
    pub digest_algorithm_der: Option<Vec<u8>>,
    /// The signer info's `signatureAlgorithm` (DER `AlgorithmIdentifier`).
    pub signature_algorithm_der: Option<Vec<u8>>,
}

/// `id-messageDigest` (1.2.840.113549.1.9.4).
const MESSAGE_DIGEST_OID: [u8; 9] = [0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x04];

impl ParsedSod {
    /// The hash the signer info digests with (`digestAlgorithm`, SHA-256 when absent); `None` when not supported.
    pub fn signer_digest(&self) -> Option<Hash> {
        match &self.digest_algorithm_der {
            Some(der) => Hash::from_algorithm_der(der),
            None => Some(Hash::Sha256),
        }
    }

    /// Whether the signed `messageDigest` is the hash (`digestAlgorithm`) of the signed content. The signature covers
    /// only the signed attributes, so without this the Data Group hashes are not covered by it: a genuine signer info
    /// could be reused with any hashes.
    pub fn message_digest_matches(&self) -> bool {
        match (&self.encap_content, &self.message_digest, self.signer_digest()) {
            (Some(content), Some(digest), Some(hash)) => hash.digest(content) == *digest,
            _ => false,
        }
    }
}

pub fn parse_sod(raw_sod: &[u8]) -> Result<ParsedSod, String> {
    let cms_root = parse_ber_tlvs(raw_sod)
        .into_iter()
        .find(|t| t.tag == 0x77)
        .map(|t| t.value)
        .unwrap_or(raw_sod);

    let content_info = parse_ber_tlvs(cms_root)
        .into_iter()
        .find(|t| t.tag == 0x30)
        .ok_or_else(|| "EF.SOD missing ContentInfo SEQUENCE".to_string())?;
    let signed_data_wrap = parse_ber_tlvs(content_info.value)
        .into_iter()
        .find(|t| t.tag == 0xA0)
        .ok_or_else(|| "EF.SOD missing [0] SignedData".to_string())?;
    let signed_data = parse_ber_tlvs(signed_data_wrap.value)
        .into_iter()
        .find(|t| t.tag == 0x30)
        .ok_or_else(|| "EF.SOD missing SignedData SEQUENCE".to_string())?;

    let mut out = ParsedSod {
        hash_algorithm: "SHA-256".to_string(),
        ..Default::default()
    };

    for child in parse_ber_tlvs(signed_data.value) {
        match child.tag {
            // encapContentInfo SEQUENCE
            0x30 => {
                for encap in parse_ber_tlvs(child.value) {
                    if encap.tag == 0xA0
                        && let Some(oct) = parse_ber_tlvs(encap.value).into_iter().find(|t| t.tag == 0x04)
                        && let Some(lds) = parse_ber_tlvs(oct.value).into_iter().find(|t| t.tag == 0x30)
                    {
                        out.encap_content = Some(oct.value.to_vec());
                        for lds_child in parse_ber_tlvs(lds.value) {
                            if lds_child.tag == 0x30 {
                                let inner = parse_ber_tlvs(lds_child.value);
                                // Check if AlgorithmIdentifier (OID child) vs DataGroupHash SEQUENCEs
                                if let Some(first) = inner.first()
                                    && first.tag == 0x06
                                {
                                    // An unknown hash is named by its OID so no Data Group is compared with it.
                                    out.hash_algorithm = match x509_cert::der::asn1::ObjectIdentifier::from_bytes(first.value) {
                                        Ok(oid) => Hash::from_oid(&oid.to_string())
                                            .map_or_else(|| oid.to_string(), |hash| hash.name().to_string()),
                                        Err(_) => "unknown".to_string(),
                                    };
                                } else {
                                    for dg_seq in inner {
                                        if dg_seq.tag == 0x30 {
                                            let pair = parse_ber_tlvs(dg_seq.value);
                                            if pair.len() >= 2
                                                && pair[0].tag == 0x02
                                                && pair[1].tag == 0x04
                                                && !pair[0].value.is_empty()
                                            {
                                                let dg_num = *pair[0].value.last().unwrap();
                                                out.dg_hashes.insert(dg_num, pair[1].value.to_vec());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // certificates [0] IMPLICIT
            0xA0 => {
                if let Some(cert) = parse_ber_tlvs(child.value).into_iter().find(|t| t.tag == 0x30) {
                    let mut der = vec![0x30];
                    encode_ber_len(&mut der, cert.value.len());
                    der.extend_from_slice(cert.value);
                    out.ds_certificate = Some(der);
                }
            }
            // signerInfos SET
            0x31 => {
                if let Some(si) = parse_ber_tlvs(child.value).into_iter().find(|t| t.tag == 0x30) {
                    let si_fields = parse_ber_tlvs(si.value);
                    // SignerInfo ::= SEQUENCE { version, sid, digestAlgorithm, [0] signedAttrs, signatureAlgorithm,
                    // signature, ... }: the two AlgorithmIdentifiers are the SEQUENCEs that start with an OID (an
                    // IssuerAndSerialNumber sid starts with a Name).
                    let mut algorithms = si_fields.iter().filter(|field| {
                        field.tag == 0x30 && parse_ber_tlvs(field.value).first().is_some_and(|first| first.tag == 0x06)
                    });
                    let mut der_of = |field: &crate::jpki_card::BerTlv<'_>| {
                        let mut der = vec![0x30];
                        encode_ber_len(&mut der, field.value.len());
                        der.extend_from_slice(field.value);
                        der
                    };
                    out.digest_algorithm_der = algorithms.next().map(&mut der_of);
                    out.signature_algorithm_der = algorithms.next().map(&mut der_of);
                    if let Some(attrs) = si_fields.iter().find(|t| t.tag == 0xA0) {
                        let mut set_der = vec![0x31];
                        encode_ber_len(&mut set_der, attrs.value.len());
                        set_der.extend_from_slice(attrs.value);
                        out.signed_attrs_set_der = Some(set_der);
                        // Attribute ::= SEQUENCE { attrType OID, attrValues SET OF value }
                        out.message_digest = parse_ber_tlvs(attrs.value)
                            .into_iter()
                            .filter(|attr| attr.tag == 0x30)
                            .find_map(|attr| {
                                let fields = parse_ber_tlvs(attr.value);
                                let (oid, values) = (fields.first()?, fields.get(1)?);
                                if oid.tag != 0x06 || oid.value != MESSAGE_DIGEST_OID || values.tag != 0x31 {
                                    return None;
                                }
                                let digest = parse_ber_tlvs(values.value).into_iter().find(|t| t.tag == 0x04)?;
                                Some(digest.value.to_vec())
                            });
                    }
                    if let Some(sig) = si_fields.iter().rfind(|t| t.tag == 0x04) {
                        out.signature = Some(sig.value.to_vec());
                    }
                }
            }
            _ => {}
        }
    }

    Ok(out)
}

/// The result of Passive Authentication.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassiveAuth {
    /// The Data Groups read hash to the values the SOD lists (`None`: none could be compared).
    pub dg_hashes_verified: Option<bool>,
    /// A CSCA of the trust store issued the SOD's DSC (`None`: the SOD has no DSC).
    pub csca_chain_valid: Option<bool>,
    /// The DSC signs the SOD's signed attributes, whose digest is of the listed DG hashes, and the DSC is anchored
    /// by a CSCA (`None`: the SOD has no signature to check). A self-signed DSC is never `Some(true)`.
    pub dsc_signature_valid: Option<bool>,
}

/// Verifies read Data Group bytes against `ParsedSod.dg_hashes`, the DSC's signature over the signed attributes
/// (RSA PKCS#1 v1.5, RSASSA-PSS or ECDSA, see `passport_signature`), and the DSC's chain to a CSCA of `csca`, with
/// both certificates valid at `unix_seconds`.
pub fn verify_passive_auth(sod: &ParsedSod, read_dgs: &[(u8, &[u8])], csca: &CscaStore, unix_seconds: u64) -> PassiveAuth {
    let dg_hash = Hash::from_name(&sod.hash_algorithm);
    let dg_hashes_verified = match dg_hash {
        Some(hash) if !sod.dg_hashes.is_empty() => {
            (!read_dgs.is_empty()).then(|| read_dgs.iter().all(|(number, bytes)| {
                sod.dg_hashes.get(number).is_some_and(|expected| hash.digest(bytes) == *expected)
            }))
        }
        _ => None,
    };

    let dsc_sig_valid = match (&sod.ds_certificate, &sod.signed_attrs_set_der, &sod.signature, &sod.signature_algorithm_der)
    {
        (Some(cert), Some(attrs), Some(sig), Some(algorithm)) => Certificate::from_der(cert)
            .ok()
            .zip(AlgorithmIdentifierOwned::from_der(algorithm).ok())
            .and_then(|(cert, algorithm)| {
                passport_signature::verify(
                    &cert.tbs_certificate.subject_public_key_info,
                    &algorithm,
                    Some(sod.signer_digest()?),
                    attrs,
                    sig,
                )
            })
            .map(|valid| valid && sod.message_digest_matches()),
        _ => None,
    };
    let csca_chain_valid = sod.ds_certificate.as_deref().map(|dsc| csca.anchors(dsc, unix_seconds));

    PassiveAuth {
        dg_hashes_verified,
        csca_chain_valid,
        dsc_signature_valid: dsc_sig_valid.map(|valid| valid && csca_chain_valid == Some(true)),
    }
}

/// Reads an ICAO 9303 ePassport using advertised PACE or legacy BAC.
/// Reads `DG1`, `DG2`, `DG11`, `DG12`, `DG14`, `DG15`, and verifies `EF.SOD` Passive Authentication.
pub fn read_passport(
    transport: &mut dyn CardTransport,
    document_number: &str,
    birth_date_yymmdd: &str,
    expiry_yymmdd: &str,
) -> Result<PassportClaims, String> {
    if document_number.is_empty() || document_number.len() > 9
        || !document_number.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'<')
        || [birth_date_yymmdd, expiry_yymmdd].iter().any(|date| date.len() != 6 || !date.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("Enter the document number and both YYMMDD dates as printed in the MRZ".into());
    }
    let mrz_info = Zeroizing::new(build_mrz_info(document_number, birth_date_yymmdd, expiry_yymmdd));
    let access = card_access(transport)?;
    let suite = access.as_deref().map(pace_suite).transpose()?.flatten();
    let (mut session, auth_protocol) = if let Some((oid, key_len, curve)) = suite {
        let pace = perform_pace_with_oid(transport, &mrz_info, oid, key_len, curve)?;
        let mut session = SecureSession::Pace(pace);
        let (_, sw) = session.transmit_sm(transport, 0, 0xA4, 0x04, 0x0C, Some(&AID_EPASSPORT), None)?;
        if sw != 0x9000 {
            return Err(format!("SM SELECT ePassport failed: SW={sw:04X}"));
        }
        (session, "PACE")
    } else {
        select_df(transport, &AID_EPASSPORT)?;
        (SecureSession::Bac(BacSession::establish(transport, &mrz_info)?), "BAC")
    };

    let mut claims = PassportClaims {
        auth_protocol: Some(auth_protocol.to_string()),
        ..Default::default()
    };

    let dg1 = session.read_ef(transport, [0x01, 0x01], 512)?;
    parse_passport_dg1(&mut claims, &dg1);
    if claims.document_number.as_deref() != Some(document_number.trim_end_matches('<'))
        || claims.birth_date.as_deref() != Some(birth_date_yymmdd)
        || claims.expiry_date.as_deref() != Some(expiry_yymmdd)
        || claims.surname.as_deref().is_none_or(str::is_empty)
    {
        return Err("Passport DG1 does not match the supplied MRZ fields".into());
    }

    let dg2 = session.read_ef(transport, [0x01, 0x02], 32768).ok();
    if let Some(ref d2) = dg2
        && let Some((bytes, media_type)) = extract_dg2_face_photo(d2)
    {
        claims.face_photo_b64u = Some(base64url_encode(&bytes));
        claims.face_photo_media_type = Some(media_type.to_string());
    }

    let dg11 = session.read_ef(transport, [0x01, 0x0B], 2048).ok();
    if let Some(ref d11) = dg11 {
        parse_passport_dg11(&mut claims, d11);
    }

    let dg12 = session.read_ef(transport, [0x01, 0x0C], 2048).ok();
    if let Some(ref d12) = dg12 {
        parse_passport_dg12(&mut claims, d12);
    }

    let dg14 = session.read_ef(transport, [0x01, 0x0E], 4096).ok();
    if let Some(ref d14) = dg14
        && !d14.is_empty()
    {
        claims.ef_dg14_b64u = Some(base64url_encode(d14));
    }

    let dg15 = session.read_ef(transport, [0x01, 0x0F], 2048).ok();
    if let Some(ref d15) = dg15
        && !d15.is_empty()
    {
        claims.ef_dg15_b64u = Some(base64url_encode(d15));
    }

    if let Ok(sod_bytes) = session.read_ef(transport, [0x01, 0x1D], 16384)
        && !sod_bytes.is_empty()
    {
        claims.ef_sod_b64u = Some(base64url_encode(&sod_bytes));
        if let Ok(parsed_sod) = parse_sod(&sod_bytes) {
            claims.sod_hash_algorithm = Some(parsed_sod.hash_algorithm.clone());
            let mut dgs: Vec<(u8, &[u8])> = vec![(1, &dg1)];
            if let Some(ref d2) = dg2 {
                dgs.push((2, d2));
            }
            if let Some(ref d11) = dg11 {
                dgs.push((11, d11));
            }
            if let Some(ref d12) = dg12 {
                dgs.push((12, d12));
            }
            if let Some(ref d14) = dg14 {
                dgs.push((14, d14));
            }
            if let Some(ref d15) = dg15 {
                dgs.push((15, d15));
            }
            let auth = verify_passive_auth(&parsed_sod, &dgs, CscaStore::bundled(), passport_signature::now_unix_seconds());
            claims.sod_dg_hashes_verified = auth.dg_hashes_verified;
            claims.sod_csca_chain_valid = auth.csca_chain_valid;
            claims.sod_dsc_signature_valid = auth.dsc_signature_valid;
        }
    }

    Ok(claims)
}

fn encode_ber_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xFF {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xFF) as u8);
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    #[cfg(not(target_family = "wasm"))]
    {
        let mut bytes = [0; N];
        getrandom::fill(&mut bytes).map_err(|_| "OS random generator unavailable")?;
        Ok(bytes)
    }
    #[cfg(target_family = "wasm")]
    Err("Passport card transport requires a native random generator".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pki(name: &str) -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/passport-pki/").to_string() + name).unwrap()
    }

    /// Passive Authentication of SODs made by OpenSSL (`tests/fixtures/passport-pki/gen.sh`).
    fn passive_auth(sod: &str, csca: &CscaStore) -> PassiveAuth {
        let (dg1, dg2) = (pki("dg1.bin"), pki("dg2.bin"));
        let sod = parse_sod(&pki(sod)).unwrap();
        assert!(sod.message_digest_matches());
        verify_passive_auth(&sod, &[(1, &dg1), (2, &dg2)], csca, crate::csca::tests::NOW)
    }

    #[test]
    fn a_dsc_issued_by_the_country_csca_is_verified() {
        let csca = CscaStore::from_master_list(&pki("master-list.ml")).unwrap();
        let auth = passive_auth("sod.der", &csca);
        assert_eq!(
            auth,
            PassiveAuth { dg_hashes_verified: Some(true), csca_chain_valid: Some(true), dsc_signature_valid: Some(true) }
        );
    }

    #[test]
    fn a_self_signed_dsc_is_not_verified() {
        let csca = CscaStore::from_master_list(&pki("master-list.ml")).unwrap();
        let auth = passive_auth("sod-self.der", &csca);
        // The signature over the SOD is right, but no CSCA anchors its signer.
        assert_eq!(auth.dg_hashes_verified, Some(true));
        assert_eq!(auth.csca_chain_valid, Some(false));
        assert_eq!(auth.dsc_signature_valid, Some(false));
    }

    #[test]
    fn a_csca_with_the_same_name_but_another_key_does_not_verify() {
        let other = CscaStore::from_certificates([pki("csca-other.der").as_slice()]);
        let auth = passive_auth("sod.der", &other);
        assert_eq!(auth.csca_chain_valid, Some(false));
        assert_eq!(auth.dsc_signature_valid, Some(false));
        // Nor does the bundled list (no "UT" CSCA).
        assert_eq!(passive_auth("sod.der", CscaStore::bundled()).dsc_signature_valid, Some(false));
    }

    /// A SOD whose signer info holds `messageDigest` attributes: the signed one is checked against the SHA-256 of the
    /// `LDSSecurityObject`, so changed Data Group hashes do not pass with a signature over the original attributes.
    #[test]
    fn the_signed_message_digest_must_match_the_data_group_hashes() {
        let sod_with = |digest: &[u8]| {
            let mut sod = build_synthetic_sod(b"dg1", b"dg2");
            // Re-build it with a signer info: SET { SEQUENCE { [0] { Attribute(messageDigest) }, OCTET STRING sig } }.
            let parsed = parse_sod(&sod).unwrap();
            assert!(parsed.encap_content.is_some());
            let attr = tlv_der(
                &[0x30],
                &[tlv_der(&[0x06], &MESSAGE_DIGEST_OID), tlv_der(&[0x31], &tlv_der(&[0x04], digest))].concat(),
            );
            let signer = tlv_der(&[0x31], &tlv_der(&[0x30], &[tlv_der(&[0xA0], &attr), tlv_der(&[0x04], &[0; 8])].concat()));
            let lds = parsed.encap_content.unwrap();
            let encap = tlv_der(&[0x30], &tlv_der(&[0xA0], &tlv_der(&[0x04], &lds)));
            let signed_data = tlv_der(&[0x30], &[encap, signer].concat());
            sod = tlv_der(&[0x77], &tlv_der(&[0x30], &tlv_der(&[0xA0], &signed_data)));
            (parse_sod(&sod).unwrap(), lds)
        };
        let lds = parse_sod(&build_synthetic_sod(b"dg1", b"dg2")).unwrap().encap_content.unwrap();
        let (good, _) = sod_with(&sha256(&lds));
        assert!(good.message_digest_matches());
        let (forged, _) = sod_with(&sha256(b"another LDSSecurityObject"));
        assert!(!forged.message_digest_matches());
        assert!(!ParsedSod::default().message_digest_matches());
    }

    /// A DG1 whose 88+ bytes are not an ASCII MRZ (a character of several bytes across a field offset) is not cut
    /// there: it panicked.
    #[test]
    fn a_dg1_that_is_not_ascii_does_not_panic() {
        let mut dg1 = "P<JPN".as_bytes().to_vec();
        dg1.extend("é".repeat(60).as_bytes());
        let mut claims = PassportClaims::default();
        parse_passport_dg1(&mut claims, &dg1);
        assert!(claims.surname.is_none() && claims.document_number.is_none());
        assert!(claims.mrz_raw.is_some());
    }

    fn mrz_claims(mrz: &str) -> PassportClaims {
        let mut claims = PassportClaims::default();
        parse_passport_dg1(&mut claims, mrz.as_bytes());
        claims
    }

    /// TD1 (a card: 3 lines of 30), the ICAO 9303 part 5 specimen, is read by its own layout, not as a TD3.
    #[test]
    fn a_td1_mrz_is_read_by_its_layout() {
        let claims = mrz_claims(concat!(
            "I<UTOD231458907<<<<<<<<<<<<<<<",
            "7408122F1204159UTO<<<<<<<<<<<6",
            "ERIKSSON<<ANNA<MARIA<<<<<<<<<<",
        ));
        assert_eq!(claims.document_code.as_deref(), Some("I"));
        assert_eq!(claims.issuing_state.as_deref(), Some("UTO"));
        assert_eq!(claims.document_number.as_deref(), Some("D23145890"));
        assert_eq!(claims.birth_date.as_deref(), Some("740812"));
        assert_eq!(claims.gender.as_deref(), Some("F"));
        assert_eq!(claims.expiry_date.as_deref(), Some("120415"));
        assert_eq!(claims.nationality.as_deref(), Some("UTO"));
        assert_eq!(claims.surname.as_deref(), Some("ERIKSSON"));
        assert_eq!(claims.given_names.as_deref(), Some("ANNA MARIA"));
    }

    /// A TD1 document number of more than 9 characters goes on in the optional data, with its check digit last.
    #[test]
    fn a_long_td1_document_number_is_read_from_the_optional_data() {
        let claims = mrz_claims(concat!(
            "I<UTOD23145890<AB112234566<<<<",
            "7408122F1204159UTO<<<<<<<<<<<4",
            "ERIKSSON<<ANNA<MARIA<<<<<<<<<<",
        ));
        assert_eq!(claims.document_number.as_deref(), Some("D23145890AB11223456"));
    }

    /// A residence card (TD1 with line breaks between its lines, as some readers give it).
    #[test]
    fn a_td1_mrz_with_line_breaks_is_read() {
        let claims = mrz_claims("IPJPNAB12345678<<<<<<<<<<<<<<<\n9001017M3001011JPN<<<<<<<<<<<0\nYAMADA<<TARO<<<<<<<<<<<<<<<<<<\n");
        assert_eq!(claims.document_number.as_deref(), Some("AB1234567"));
        assert_eq!(claims.nationality.as_deref(), Some("JPN"));
        assert_eq!(claims.surname.as_deref(), Some("YAMADA"));
        assert_eq!(claims.given_names.as_deref(), Some("TARO"));
    }

    /// TD3 (a passport book: 2 lines of 44) is read as before; a length of neither layout gives no fields.
    #[test]
    fn a_td3_mrz_is_still_read_and_other_lengths_are_not() {
        let td3 = concat!(
            "P<UTOERIKSSON<<ANNA<MARIA<<<<<<<<<<<<<<<<<<<",
            "L898902C36UTO7408122F1204159ZE184226B<<<<<10",
        );
        let claims = mrz_claims(td3);
        assert_eq!(claims.document_code.as_deref(), Some("P"));
        assert_eq!(claims.document_number.as_deref(), Some("L898902C3"));
        assert_eq!(claims.nationality.as_deref(), Some("UTO"));
        assert_eq!(claims.birth_date.as_deref(), Some("740812"));
        assert_eq!(claims.surname.as_deref(), Some("ERIKSSON"));
        assert_eq!(claims.given_names.as_deref(), Some("ANNA MARIA"));
        let longer = mrz_claims(&format!("{td3}<"));
        assert!(longer.document_number.is_none() && longer.mrz_raw.is_some());
    }

    fn tlv_der(tag: &[u8], val: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        encode_ber_len(&mut out, val.len());
        out.extend_from_slice(val);
        out
    }

    fn build_synthetic_sod(dg1: &[u8], dg2: &[u8]) -> Vec<u8> {
        let h1 = sha256(dg1);
        let h2 = sha256(dg2);
        let dg1_entry = tlv_der(&[0x30], &[tlv_der(&[0x02], &[0x01]), tlv_der(&[0x04], &h1)].concat());
        let dg2_entry = tlv_der(&[0x30], &[tlv_der(&[0x02], &[0x02]), tlv_der(&[0x04], &h2)].concat());
        let dg_hashes = tlv_der(&[0x30], &[dg1_entry, dg2_entry].concat());
        let sha256_oid = [0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
        let alg_id = tlv_der(&[0x30], &tlv_der(&[0x06], &sha256_oid));
        let lds_sec_obj = tlv_der(&[0x30], &[alg_id, dg_hashes].concat());
        let encap = tlv_der(&[0x30], &tlv_der(&[0xA0], &tlv_der(&[0x04], &lds_sec_obj)));
        let signed_data = tlv_der(&[0x30], &encap);
        let content_info = tlv_der(&[0x30], &tlv_der(&[0xA0], &signed_data));
        tlv_der(&[0x77], &content_info)
    }

    struct MockBacPassportCard {
        k_enc: [u8; 16],
        k_mac: [u8; 16],
        rnd_icc: [u8; 8],
        k_icc: [u8; 16],
        ks_enc: [u8; 16],
        ks_mac: [u8; 16],
        ssc: u64,
        selected_fid: [u8; 2],
        dg1: Vec<u8>,
        dg2: Vec<u8>,
        dg11: Vec<u8>,
        dg12: Vec<u8>,
        sod: Vec<u8>,
    }

    impl CardTransport for MockBacPassportCard {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            let (cla, ins, p1, p2) = (apdu[0], apdu[1], apdu[2], apdu[3]);
            // Reject PACE MSE:Set AT with 6D00 so read_passport falls back to BAC
            if (cla, ins) == (0x00, 0x22) {
                return Ok(vec![0x6D, 0x00]);
            }
            if (cla, ins, p1, p2) == (0x00, 0xA4, 0x04, 0x0C) {
                return Ok(vec![0x90, 0x00]);
            }
            if (cla, ins, p1, p2) == (0x00, 0x84, 0x00, 0x00) {
                let mut out = self.rnd_icc.to_vec();
                out.extend_from_slice(&[0x90, 0x00]);
                return Ok(out);
            }
            if (cla, ins, p1, p2) == (0x00, 0x82, 0x00, 0x00) {
                let e_ifd = &apdu[5..37];
                let s = tdes_cbc_decrypt(&self.k_enc, e_ifd).unwrap();
                let rnd_ifd: [u8; 8] = s[0..8].try_into().unwrap();
                let k_ifd: [u8; 16] = s[16..32].try_into().unwrap();

                let mut resp_plain = [0u8; 32];
                resp_plain[0..8].copy_from_slice(&self.rnd_icc);
                resp_plain[8..16].copy_from_slice(&rnd_ifd);
                resp_plain[16..32].copy_from_slice(&self.k_icc);
                let e_icc = tdes_cbc_encrypt(&self.k_enc, &resp_plain);
                let m_icc = retail_mac(&self.k_mac, &e_icc);

                let mut k_seed = [0u8; 16];
                for i in 0..16 {
                    k_seed[i] = k_ifd[i] ^ self.k_icc[i];
                }
                self.ks_enc = derive_des_key_16(&k_seed, 1);
                self.ks_mac = derive_des_key_16(&k_seed, 2);
                let mut ssc_bytes = [0u8; 8];
                ssc_bytes[0..4].copy_from_slice(&self.rnd_icc[4..8]);
                ssc_bytes[4..8].copy_from_slice(&rnd_ifd[4..8]);
                self.ssc = u64::from_be_bytes(ssc_bytes);

                let mut out = Vec::new();
                out.extend_from_slice(&e_icc);
                out.extend_from_slice(&m_icc);
                out.extend_from_slice(&[0x90, 0x00]);
                return Ok(out);
            }
            if cla == 0x0C {
                self.ssc = self.ssc.wrapping_add(1);
                let lc = apdu[4] as usize;
                let tlvs = parse_ber_tlvs(&apdu[5..5 + lc]);
                let plain_data = tlvs.iter().find(|t| t.tag == 0x87).map(|t| {
                    let dec = tdes_cbc_decrypt(&self.ks_enc, &t.value[1..]).unwrap();
                    iso9797_unpad(&dec).unwrap().to_vec()
                });
                let le = tlvs.iter().find(|t| t.tag == 0x97).map(|t| t.value[0] as usize);

                let mut resp_plain: Option<Vec<u8>> = None;
                let mut sw = [0x90u8, 0x00u8];
                if ins == 0xA4 {
                    let fid = plain_data.unwrap();
                    self.selected_fid = [fid[0], fid[1]];
                } else if ins == 0xB0 {
                    let offset = (((p1 & 0x7F) as usize) << 8) | (p2 as usize);
                    let file: &[u8] = match self.selected_fid {
                        [0x01, 0x01] => &self.dg1,
                        [0x01, 0x02] => &self.dg2,
                        [0x01, 0x0B] => &self.dg11,
                        [0x01, 0x0C] => &self.dg12,
                        [0x01, 0x1D] => &self.sod,
                        _ => {
                            sw = [0x6A, 0x82];
                            &[]
                        }
                    };
                    if sw == [0x90, 0x00] {
                        if offset >= file.len() {
                            sw = [0x6B, 0x00];
                        } else {
                            let end = (offset + le.unwrap_or(200)).min(file.len());
                            resp_plain = Some(file[offset..end].to_vec());
                        }
                    }
                }

                self.ssc = self.ssc.wrapping_add(1);
                let mut out = Vec::new();
                let mut mac_in = self.ssc.to_be_bytes().to_vec();
                if let Some(p) = resp_plain {
                    let enc = tdes_cbc_encrypt(&self.ks_enc, &iso9797_pad_block(&p, 8));
                    let mut do87 = vec![0x87];
                    encode_ber_len(&mut do87, 1 + enc.len());
                    do87.push(0x01);
                    do87.extend_from_slice(&enc);
                    mac_in.extend_from_slice(&do87);
                    out.extend_from_slice(&do87);
                }
                let do99 = [0x99, 0x02, sw[0], sw[1]];
                mac_in.extend_from_slice(&do99);
                out.extend_from_slice(&do99);
                let mac = retail_mac(&self.ks_mac, &mac_in);
                out.extend_from_slice(&[0x8E, 0x08]);
                out.extend_from_slice(&mac);
                out.extend_from_slice(&sw);
                return Ok(out);
            }
            Ok(vec![0x6D, 0x00])
        }
    }

    struct MockPacePassportCard {
        k_enc_pi: Vec<u8>,
        nonce: [u8; 16],
        picc1_priv: [u8; 32],
        picc2_priv: [u8; 32],
        g_prime: [u8; 65],
        pcd2_pub: Vec<u8>,
        k_enc: Vec<u8>,
        k_mac: Vec<u8>,
        ssc: u128,
        selected_fid: [u8; 2],
        dg1: Vec<u8>,
        dg2: Vec<u8>,
        sod: Vec<u8>,
    }

    impl CardTransport for MockPacePassportCard {
        fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
            let (cla, ins, p1, p2) = (apdu[0], apdu[1], apdu[2], apdu[3]);
            if (cla, ins, p1, p2) == (0, 0xA4, 2, 0x0c) {
                assert_eq!(&apdu[5..], &[1, 0x1c]);
                return Ok(vec![0x90, 0]);
            }
            if (cla, ins) == (0, 0xb0) {
                let mut fields = tlv_der(&[6], &PACE_ECDH_GM_AES256_OID);
                fields.extend([2, 1, 2, 2, 1, PACE_PARAM_ID_P256]);
                let mut access = tlv_der(&[0x31], &tlv_der(&[0x30], &fields));
                access.extend([0x90, 0]);
                return Ok(access);
            }
            if (cla, ins) == (0x00, 0x22) {
                return Ok(vec![0x90, 0x00]);
            }
            if ins == 0x86 {
                let lc = apdu[4] as usize;
                let outer = parse_ber_tlvs(&apdu[5..5 + lc]);
                let inner = parse_ber_tlvs(outer[0].value);
                let (tag, val) = inner.first().map(|item| (item.tag, item.value)).unwrap_or((0x80, &[]));
                let resp_inner = match tag {
                    0x80 => {
                        let enc = aes_cbc_encrypt(&self.k_enc_pi, &[0u8; 16], &self.nonce);
                        tlv_der(&[0x80], &enc)
                    }
                    0x81 => {
                        let picc1_pub = p256_base_mul_uncompressed(&self.picc1_priv).unwrap();
                        let h = p256_point_mul_uncompressed(&self.picc1_priv, val).unwrap();
                        let mut s_scalar = [0u8; 32];
                        s_scalar[16..32].copy_from_slice(&self.nonce);
                        let sg = p256_base_mul_uncompressed(&s_scalar).unwrap();
                        self.g_prime = p256_point_add_uncompressed(&sg, &h).unwrap();
                        tlv_der(&[0x82], &picc1_pub)
                    }
                    0x83 => {
                        self.pcd2_pub = val.to_vec();
                        let picc2_pub = p256_point_mul_uncompressed(&self.picc2_priv, &self.g_prime).unwrap();
                        let shared = p256_point_mul_uncompressed(&self.picc2_priv, val).unwrap();
                        let z = &shared[1..33];
                        self.k_enc = pace_kdf(z, 1, 32);
                        self.k_mac = pace_kdf(z, 2, 32);
                        tlv_der(&[0x84], &picc2_pub)
                    }
                    0x85 => {
                        let t_picc_in = pace_auth_token_input(&PACE_ECDH_GM_AES256_OID, &self.pcd2_pub);
                        let t_picc = &aes_cmac(&self.k_mac, &t_picc_in)[..8];
                        tlv_der(&[0x86], t_picc)
                    }
                    _ => return Ok(vec![0x6A, 0x80]),
                };
                let mut out = tlv_der(&[0x7C], &resp_inner);
                out.extend_from_slice(&[0x90, 0x00]);
                return Ok(out);
            }
            if cla == 0x0C {
                self.ssc = self.ssc.wrapping_add(1);
                let lc = apdu[4] as usize;
                let tlvs = parse_ber_tlvs(&apdu[5..5 + lc]);
                let iv = aes_encrypt_block(&self.k_enc, self.ssc.to_be_bytes());
                let plain_data = tlvs.iter().find(|t| t.tag == 0x87).map(|t| {
                    let dec = aes_cbc_decrypt(&self.k_enc, &iv, &t.value[1..]).unwrap();
                    iso9797_unpad(&dec).unwrap().to_vec()
                });
                let le = tlvs.iter().find(|t| t.tag == 0x97).map(|t| t.value[0] as usize);

                let mut resp_plain: Option<Vec<u8>> = None;
                let mut sw = [0x90u8, 0x00u8];
                if ins == 0xA4 && p1 == 0x04 {
                    // SELECT DF
                } else if ins == 0xA4 {
                    let fid = plain_data.unwrap();
                    self.selected_fid = [fid[0], fid[1]];
                } else if ins == 0xB0 {
                    let offset = (((p1 & 0x7F) as usize) << 8) | (p2 as usize);
                    let file: &[u8] = match self.selected_fid {
                        [0x01, 0x01] => &self.dg1,
                        [0x01, 0x02] => &self.dg2,
                        [0x01, 0x1D] => &self.sod,
                        _ => {
                            sw = [0x6A, 0x82];
                            &[]
                        }
                    };
                    if sw == [0x90, 0x00] {
                        if offset >= file.len() {
                            sw = [0x6B, 0x00];
                        } else {
                            let end = (offset + le.unwrap_or(200)).min(file.len());
                            resp_plain = Some(file[offset..end].to_vec());
                        }
                    }
                }

                self.ssc = self.ssc.wrapping_add(1);
                let resp_iv = aes_encrypt_block(&self.k_enc, self.ssc.to_be_bytes());
                let mut out = Vec::new();
                let mut mac_in = self.ssc.to_be_bytes().to_vec();
                if let Some(p) = resp_plain {
                    let enc = aes_cbc_encrypt(&self.k_enc, &resp_iv, &iso9797_pad_block(&p, 16));
                    let mut do87 = vec![0x87];
                    encode_ber_len(&mut do87, 1 + enc.len());
                    do87.push(0x01);
                    do87.extend_from_slice(&enc);
                    mac_in.extend_from_slice(&do87);
                    out.extend_from_slice(&do87);
                }
                let do99 = [0x99, 0x02, sw[0], sw[1]];
                mac_in.extend_from_slice(&do99);
                out.extend_from_slice(&do99);
                let mac = aes_cmac(&self.k_mac, &iso9797_pad_block(&mac_in, 16));
                out.extend_from_slice(&[0x8E, 0x08]);
                out.extend_from_slice(&mac[..8]);
                out.extend_from_slice(&sw);
                return Ok(out);
            }
            Ok(vec![0x6D, 0x00])
        }
    }

    #[test]
    fn mrz_pace_kdf_matches_icao_9303_part_11_appendix_i() {
        let seed = sha1(b"C11T002JM496081222310314");
        assert_eq!(seed, [
            0x89, 0x4d, 0x03, 0xf1, 0x48, 0xc6, 0x26, 0x5e, 0x89, 0x84,
            0x5b, 0x21, 0x88, 0x56, 0xea, 0x34, 0xd0, 0x0e, 0xf8, 0xe8,
        ]);
        assert_eq!(pace_kdf(&seed, 3, 16), [
            0x4e, 0x6f, 0x6f, 0xbf, 0x7b, 0xe7, 0x48, 0xb9,
            0x32, 0xc7, 0xb7, 0x41, 0x61, 0xbb, 0xa9, 0xdf,
        ]);
    }

    #[test]
    fn a_passport_advertising_pace_never_retries_authentication_with_bac() {
        struct PaceFailure;
        impl CardTransport for PaceFailure {
            fn transmit(&mut self, apdu: &[u8]) -> Result<Vec<u8>, String> {
                match apdu {
                    [0, 0xa4, 0, 0x0c, 2, 0x3f, 0] | [0, 0xa4, 2, 0x0c, 2, 1, 0x1c] => Ok(vec![0x90, 0]),
                    [0, 0xb0, 0, 0, 0] => {
                        let mut fields = tlv_der(&[6], &PACE_ECDH_GM_AES256_OID);
                        fields.extend([2, 1, 2, 2, 1, 0x0F]);
                        let mut access = tlv_der(&[0x31], &tlv_der(&[0x30], &fields));
                        access.extend([0x90, 0]);
                        Ok(access)
                    }
                    [0, 0x22, 0xc1, 0xa4, .., 0x84, 1, 0x0f] => Ok(vec![0x69, 0x82]),
                    _ => panic!("unexpected fallback from advertised PACE"),
                }
            }
        }
        let error = read_passport(&mut PaceFailure, "TK1234567", "900101", "300101").unwrap_err();
        assert!(error.contains("PACE MSE:Set AT"));
    }

    #[test]
    fn mock_passport_bac_fallback_and_dg11_dg12_sod_populates_claims() {
        let mrz_info = build_mrz_info("TK1234567", "900101", "300101");
        let h = sha1(mrz_info.as_bytes());
        let k_seed: [u8; 16] = h[..16].try_into().unwrap();
        let k_enc = derive_des_key_16(&k_seed, 1);
        let k_mac = derive_des_key_16(&k_seed, 2);

        let line1 = "P<JPNYAMADA<<TARO<<<<<<<<<<<<<<<<<<<<<<<<<<<";
        let line2 = "TK12345671JPN9001011M3001015<<<<<<<<<<<<<<00";
        let mrz = format!("{line1}{line2}");
        let mut dg1 = vec![0x61, 0x5B, 0x5F, 0x1F, 0x58];
        dg1.extend_from_slice(mrz.as_bytes());
        let dg2 = vec![0x75, 0x08, 0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        let dg11 = tlv_der(&[0x6B], &tlv_der(&[0x5F, 0x11], b"TOKYO"));
        let dg12 = tlv_der(&[0x6C], &tlv_der(&[0x5F, 0x26], b"20200101"));
        let sod = build_synthetic_sod(&dg1, &dg2);

        let mut card = MockBacPassportCard {
            k_enc,
            k_mac,
            rnd_icc: [0xA1; 8],
            k_icc: [0xB2; 16],
            ks_enc: [0; 16],
            ks_mac: [0; 16],
            ssc: 0,
            selected_fid: [0, 0],
            dg1,
            dg2,
            dg11,
            dg12,
            sod,
        };

        let claims = read_passport(&mut card, "TK1234567", "900101", "300101").unwrap();
        assert_eq!(claims.auth_protocol.as_deref(), Some("BAC"));
        assert_eq!(claims.surname.as_deref(), Some("YAMADA"));
        assert_eq!(claims.birth_place.as_deref(), Some("TOKYO"));
        assert_eq!(claims.issue_date.as_deref(), Some("20200101"));
        assert_eq!(claims.sod_hash_algorithm.as_deref(), Some("SHA-256"));
        assert_eq!(claims.sod_dg_hashes_verified, Some(false));
    }

    #[test]
    fn mock_passport_pace_aes256_and_sod_hash_verification() {
        let mrz_info = build_mrz_info("TK1234567", "900101", "300101");
        let k_pi = &sha1(mrz_info.as_bytes());
        let k_enc_pi = pace_kdf(k_pi, 3, 32);

        let line1 = "P<JPNYAMADA<<HANAKO<<<<<<<<<<<<<<<<<<<<<<<<<";
        let line2 = "TK12345671JPN9001011F3001015<<<<<<<<<<<<<<00";
        let mrz = format!("{line1}{line2}");
        let mut dg1 = vec![0x61, 0x5B, 0x5F, 0x1F, 0x58];
        dg1.extend_from_slice(mrz.as_bytes());
        let dg2 = vec![0x75, 0x08, 0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        let sod = build_synthetic_sod(&dg1, &dg2);

        let mut card = MockPacePassportCard {
            k_enc_pi,
            nonce: [0x42; 16],
            picc1_priv: [0x15; 32],
            picc2_priv: [0x27; 32],
            g_prime: [0; 65],
            pcd2_pub: Vec::new(),
            k_enc: Vec::new(),
            k_mac: Vec::new(),
            ssc: 0,
            selected_fid: [0, 0],
            dg1,
            dg2,
            sod,
        };

        let claims = read_passport(&mut card, "TK1234567", "900101", "300101").unwrap();
        assert_eq!(claims.auth_protocol.as_deref(), Some("PACE"));
        assert_eq!(claims.given_names.as_deref(), Some("HANAKO"));
        assert_eq!(claims.sod_dg_hashes_verified, Some(true));
    }
}
