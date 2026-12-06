// SPDX-License-Identifier: AGPL-3.0-only
//! Cryptographic OID metadata, quantum-safety classification, and RFC 6962 SCT decoding.

use std::fmt::Write;

use der::{
    Decode, Sequence,
    asn1::{ObjectIdentifier, OctetString, Uint},
};
use x509_cert::spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned};

use super::hex;

pub const OID_ALT_SPKI: &str = "2.5.29.72";
pub const OID_ALT_SIG_ALG: &str = "2.5.29.73";
pub const OID_ALT_SIG_VAL: &str = "2.5.29.74";
pub const OID_RELATED_CERT: &str = "1.3.6.1.5.5.7.1.36";
pub const OID_CT_PRECERT_SCTS: &str = "1.3.6.1.4.1.11129.2.4.2";
pub const OID_CT_OCSP_SCTS: &str = "1.3.6.1.4.1.11129.2.4.5";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuantumCategory {
    LegacyWeak,
    Classical,
    Hybrid,
    PostQuantum,
    Hash,
    Unknown,
}

impl QuantumCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::LegacyWeak => "Legacy / weak",
            Self::Classical => "Classical (quantum-vulnerable)",
            Self::Hybrid => "Hybrid (classical + PQC)",
            Self::PostQuantum => "Post-quantum",
            Self::Hash => "Hash / XOF",
            Self::Unknown => "Unclassified",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlgProfile {
    pub name: &'static str,
    pub category: QuantumCategory,
    pub nist_level: Option<u8>,
}

pub fn lookup_algorithm(oid: &str) -> Option<AlgProfile> {
    let p = |name, category, nist_level| {
        Some(AlgProfile {
            name,
            category,
            nist_level,
        })
    };
    match oid {
        // Legacy / weak algorithms
        "1.2.840.113549.2.5" => p("MD5", QuantumCategory::LegacyWeak, None),
        "1.3.14.3.2.26" => p("SHA-1", QuantumCategory::LegacyWeak, None),
        "1.2.840.113549.1.1.4" => p("md5WithRSAEncryption", QuantumCategory::LegacyWeak, None),
        "1.2.840.113549.1.1.5" => p("sha1WithRSAEncryption", QuantumCategory::LegacyWeak, None),
        "1.2.840.10045.4.1" => p("ecdsa-with-SHA1", QuantumCategory::LegacyWeak, None),

        // Classical asymmetric algorithms
        "1.2.840.113549.1.1.1" => p("rsaEncryption", QuantumCategory::Classical, None),
        "1.2.840.113549.1.1.10" => p("RSASSA-PSS", QuantumCategory::Classical, None),
        "1.2.840.113549.1.1.11" => p("sha256WithRSAEncryption", QuantumCategory::Classical, None),
        "1.2.840.113549.1.1.12" => p("sha384WithRSAEncryption", QuantumCategory::Classical, None),
        "1.2.840.113549.1.1.13" => p("sha512WithRSAEncryption", QuantumCategory::Classical, None),
        "1.2.840.10045.2.1" => p("id-ecPublicKey", QuantumCategory::Classical, None),
        "1.2.840.10045.4.3.2" => p("ecdsa-with-SHA256", QuantumCategory::Classical, None),
        "1.2.840.10045.4.3.3" => p("ecdsa-with-SHA384", QuantumCategory::Classical, None),
        "1.2.840.10045.4.3.4" => p("ecdsa-with-SHA512", QuantumCategory::Classical, None),
        "1.2.840.10045.3.1.7" => p("secp256r1 (P-256)", QuantumCategory::Classical, None),
        "1.3.132.0.34" => p("secp384r1 (P-384)", QuantumCategory::Classical, None),
        "1.3.132.0.35" => p("secp521r1 (P-521)", QuantumCategory::Classical, None),
        "1.3.101.110" => p("X25519", QuantumCategory::Classical, None),
        "1.3.101.111" => p("X448", QuantumCategory::Classical, None),
        "1.3.101.112" => p("Ed25519", QuantumCategory::Classical, None),
        "1.3.101.113" => p("Ed448", QuantumCategory::Classical, None),

        // Modern hash / XOF algorithms
        "2.16.840.1.101.3.4.2.1" => p("SHA-256", QuantumCategory::Hash, None),
        "2.16.840.1.101.3.4.2.2" => p("SHA-384", QuantumCategory::Hash, None),
        "2.16.840.1.101.3.4.2.3" => p("SHA-512", QuantumCategory::Hash, None),
        "2.16.840.1.101.3.4.2.8" => p("SHA3-256", QuantumCategory::Hash, None),
        "2.16.840.1.101.3.4.2.9" => p("SHA3-384", QuantumCategory::Hash, None),
        "2.16.840.1.101.3.4.2.10" => p("SHA3-512", QuantumCategory::Hash, None),
        "2.16.840.1.101.3.4.2.11" => p("SHAKE128", QuantumCategory::Hash, None),
        "2.16.840.1.101.3.4.2.12" => p("SHAKE256", QuantumCategory::Hash, None),

        // NIST FIPS 203: ML-KEM
        "2.16.840.1.101.3.4.4.1" => p("ML-KEM-512", QuantumCategory::PostQuantum, Some(1)),
        "2.16.840.1.101.3.4.4.2" => p("ML-KEM-768", QuantumCategory::PostQuantum, Some(3)),
        "2.16.840.1.101.3.4.4.3" => p("ML-KEM-1024", QuantumCategory::PostQuantum, Some(5)),

        // NIST FIPS 204: ML-DSA and HashML-DSA
        "2.16.840.1.101.3.4.3.17" => p("ML-DSA-44", QuantumCategory::PostQuantum, Some(2)),
        "2.16.840.1.101.3.4.3.18" => p("ML-DSA-65", QuantumCategory::PostQuantum, Some(3)),
        "2.16.840.1.101.3.4.3.19" => p("ML-DSA-87", QuantumCategory::PostQuantum, Some(5)),
        "2.16.840.1.101.3.4.3.32" => p(
            "HashML-DSA-44-with-SHA512",
            QuantumCategory::PostQuantum,
            Some(2),
        ),
        "2.16.840.1.101.3.4.3.33" => p(
            "HashML-DSA-65-with-SHA512",
            QuantumCategory::PostQuantum,
            Some(3),
        ),
        "2.16.840.1.101.3.4.3.34" => p(
            "HashML-DSA-87-with-SHA512",
            QuantumCategory::PostQuantum,
            Some(5),
        ),

        // NIST FIPS 205: SLH-DSA
        "2.16.840.1.101.3.4.3.20" => p("SLH-DSA-SHA2-128s", QuantumCategory::PostQuantum, Some(1)),
        "2.16.840.1.101.3.4.3.21" => p("SLH-DSA-SHA2-128f", QuantumCategory::PostQuantum, Some(1)),
        "2.16.840.1.101.3.4.3.22" => p("SLH-DSA-SHA2-192s", QuantumCategory::PostQuantum, Some(3)),
        "2.16.840.1.101.3.4.3.23" => p("SLH-DSA-SHA2-192f", QuantumCategory::PostQuantum, Some(3)),
        "2.16.840.1.101.3.4.3.24" => p("SLH-DSA-SHA2-256s", QuantumCategory::PostQuantum, Some(5)),
        "2.16.840.1.101.3.4.3.25" => p("SLH-DSA-SHA2-256f", QuantumCategory::PostQuantum, Some(5)),
        "2.16.840.1.101.3.4.3.26" => p("SLH-DSA-SHAKE-128s", QuantumCategory::PostQuantum, Some(1)),
        "2.16.840.1.101.3.4.3.27" => p("SLH-DSA-SHAKE-128f", QuantumCategory::PostQuantum, Some(1)),
        "2.16.840.1.101.3.4.3.28" => p("SLH-DSA-SHAKE-192s", QuantumCategory::PostQuantum, Some(3)),
        "2.16.840.1.101.3.4.3.29" => p("SLH-DSA-SHAKE-192f", QuantumCategory::PostQuantum, Some(3)),
        "2.16.840.1.101.3.4.3.30" => p("SLH-DSA-SHAKE-256s", QuantumCategory::PostQuantum, Some(5)),
        "2.16.840.1.101.3.4.3.31" => p("SLH-DSA-SHAKE-256f", QuantumCategory::PostQuantum, Some(5)),

        // Stateful hash-based signatures (RFC 8708 / RFC 9708)
        "1.2.840.113549.1.9.16.3.17" => {
            p("id-alg-hss-lms-hashsig", QuantumCategory::PostQuantum, None)
        }
        "1.3.6.1.5.5.7.6.34" => p("id-alg-xmss-hashsig", QuantumCategory::PostQuantum, None),
        "1.3.6.1.5.5.7.6.35" => p("id-alg-xmssmt-hashsig", QuantumCategory::PostQuantum, None),

        // IETF LAMPS Composite Signatures (hybrid classical + ML-DSA)
        "1.3.6.1.5.5.7.6.37" => p(
            "MLDSA44-RSA2048-PSS-SHA256",
            QuantumCategory::Hybrid,
            Some(2),
        ),
        "1.3.6.1.5.5.7.6.38" => p(
            "MLDSA44-RSA2048-PKCS15-SHA256",
            QuantumCategory::Hybrid,
            Some(2),
        ),
        "1.3.6.1.5.5.7.6.39" => p("MLDSA44-Ed25519-SHA512", QuantumCategory::Hybrid, Some(2)),
        "1.3.6.1.5.5.7.6.40" => p(
            "MLDSA44-ECDSA-P256-SHA256",
            QuantumCategory::Hybrid,
            Some(2),
        ),
        "1.3.6.1.5.5.7.6.45" => p(
            "MLDSA65-RSA3072-PSS-SHA512",
            QuantumCategory::Hybrid,
            Some(3),
        ),
        "1.3.6.1.5.5.7.6.46" => p(
            "MLDSA65-RSA3072-PKCS15-SHA512",
            QuantumCategory::Hybrid,
            Some(3),
        ),
        "1.3.6.1.5.5.7.6.47" => p(
            "MLDSA65-RSA4096-PSS-SHA512",
            QuantumCategory::Hybrid,
            Some(3),
        ),
        "1.3.6.1.5.5.7.6.48" => p(
            "MLDSA65-RSA4096-PKCS15-SHA512",
            QuantumCategory::Hybrid,
            Some(3),
        ),
        "1.3.6.1.5.5.7.6.49" => p(
            "MLDSA65-ECDSA-P256-SHA512",
            QuantumCategory::Hybrid,
            Some(3),
        ),
        "1.3.6.1.5.5.7.6.50" => p(
            "MLDSA65-ECDSA-P384-SHA512",
            QuantumCategory::Hybrid,
            Some(3),
        ),
        "1.3.6.1.5.5.7.6.52" => p("MLDSA65-Ed25519-SHA512", QuantumCategory::Hybrid, Some(3)),
        "1.3.6.1.5.5.7.6.53" => p(
            "MLDSA87-ECDSA-P384-SHA512",
            QuantumCategory::Hybrid,
            Some(5),
        ),
        "1.3.6.1.5.5.7.6.55" => p("MLDSA87-Ed448-SHAKE256", QuantumCategory::Hybrid, Some(5)),
        "1.3.6.1.5.5.7.6.57" => p(
            "MLDSA87-ECDSA-P521-SHA512",
            QuantumCategory::Hybrid,
            Some(5),
        ),

        _ => None,
    }
}

pub fn lookup_extension_or_attr(oid: &str) -> Option<&'static str> {
    Some(match oid {
        "1.2.840.113549.1.7.2" => "signedData",
        "1.2.840.113549.1.9.3" => "contentType",
        "1.2.840.113549.1.9.4" => "messageDigest",
        "1.2.840.113549.1.9.5" => "signingTime",
        "1.2.840.113549.1.9.16.2.14" => "signatureTimeStampToken",
        "1.2.840.113549.1.9.16.2.23" => "certValues",
        "1.2.840.113549.1.9.16.2.24" => "revocationValues",
        "1.2.840.113549.1.9.16.2.48" => "archiveTimeStampV2",
        "0.4.0.1733.2.4" => "archiveTimeStampV3",
        "1.2.840.113549.1.9.16.1.4" => "id-ct-TSTInfo",
        "1.3.6.1.5.5.7.48.1.1" => "id-pkix-ocsp-basic",
        "1.3.6.1.5.5.7.48.1.2" => "OCSP nonce",
        "1.3.6.1.5.5.7.1.1" => "Authority Information Access",
        "1.3.6.1.5.5.7.1.24" => "TLS Feature (OCSP Must-Staple)",
        OID_RELATED_CERT => "Related Certificate",
        "2.5.29.14" => "Subject Key Identifier",
        "2.5.29.15" => "Key Usage",
        "2.5.29.17" => "Subject Alternative Name",
        "2.5.29.19" => "Basic Constraints",
        "2.5.29.20" => "CRL Number",
        "2.5.29.21" => "CRL Reason",
        "2.5.29.24" => "Invalidity Date",
        "2.5.29.27" => "Delta CRL Indicator",
        "2.5.29.28" => "Issuing Distribution Point",
        "2.5.29.29" => "Certificate Issuer",
        "2.5.29.31" => "CRL Distribution Points",
        "2.5.29.32" => "Certificate Policies",
        "2.5.29.35" => "Authority Key Identifier",
        "2.5.29.37" => "Extended Key Usage",
        OID_ALT_SPKI => "Subject Alternative Public Key Info (Catalyst)",
        OID_ALT_SIG_ALG => "Alternative Signature Algorithm (Catalyst)",
        OID_ALT_SIG_VAL => "Alternative Signature Value (Catalyst)",
        OID_CT_PRECERT_SCTS => "CT Precertificate SCTs",
        "1.3.6.1.4.1.11129.2.4.3" => "CT Precertificate Poison",
        OID_CT_OCSP_SCTS => "CT OCSP SCTs",
        _ => return None,
    })
}

pub fn oid_label(oid: ObjectIdentifier) -> String {
    let value = oid.to_string();
    if let Some(profile) = lookup_algorithm(&value) {
        return format!("{} ({value})", profile.name);
    }
    if let Some(label) = lookup_extension_or_attr(&value) {
        return format!("{label} ({value})");
    }
    value
}

#[derive(Sequence)]
struct RsaPublicKey {
    modulus: Uint,
    _exponent: Uint,
}

/// Extract the effective RSA modulus bit length when SPKI holds an RSA key.
pub fn rsa_modulus_bits(spki: &SubjectPublicKeyInfoOwned) -> Option<usize> {
    let oid = spki.algorithm.oid.to_string();
    if oid != "1.2.840.113549.1.1.1" && oid != "1.2.840.113549.1.1.10" {
        return None;
    }
    let key = RsaPublicKey::from_der(spki.subject_public_key.raw_bytes()).ok()?;
    let bytes = key.modulus.as_bytes();
    let first_nonzero = bytes.iter().position(|&b| b != 0)?;
    let significant = &bytes[first_nonzero..];
    let leading_zeros = significant[0].leading_zeros() as usize;
    Some(significant.len() * 8 - leading_zeros)
}

pub fn format_key_size(spki: &SubjectPublicKeyInfoOwned) -> String {
    let raw_bytes = spki.subject_public_key.raw_bytes().len();
    if let Some(bits) = rsa_modulus_bits(spki) {
        format!("{bits} bits (RSA modulus) · {raw_bytes} bytes")
    } else {
        format!(
            "{} bits · {raw_bytes} bytes",
            spki.subject_public_key.bit_len()
        )
    }
}

pub fn classify_algorithm(alg: &AlgorithmIdentifierOwned) -> (QuantumCategory, Option<u8>) {
    let oid = alg.oid.to_string();
    lookup_algorithm(&oid)
        .map(|p| (p.category, p.nist_level))
        .unwrap_or((QuantumCategory::Unknown, None))
}

pub fn classify_spki(spki: &SubjectPublicKeyInfoOwned) -> (QuantumCategory, Option<u8>) {
    if let Some(bits) = rsa_modulus_bits(spki)
        && bits < 2048
    {
        return (QuantumCategory::LegacyWeak, None);
    }
    classify_algorithm(&spki.algorithm)
}

pub fn format_profile(category: QuantumCategory, nist_level: Option<u8>) -> String {
    match nist_level {
        Some(level) => format!("{} · NIST Level {level}", category.label()),
        None => category.label().to_owned(),
    }
}

/// Combine primary key/signature and optional Catalyst alternative key/signature
/// into a single human-readable cryptographic posture label plus weak-algorithm warnings.
pub fn summarize_certificate_posture(
    spki: &SubjectPublicKeyInfoOwned,
    sig_alg: &AlgorithmIdentifierOwned,
    alt_spki: Option<&SubjectPublicKeyInfoOwned>,
    alt_sig_alg: Option<&AlgorithmIdentifierOwned>,
) -> (String, Vec<String>) {
    let (key_cat, key_level) = classify_spki(spki);
    let (sig_cat, sig_level) = classify_algorithm(sig_alg);
    let alt_key = alt_spki.map(classify_spki);
    let alt_sig = alt_sig_alg.map(classify_algorithm);

    let mut warnings = Vec::new();
    if let Some(bits) = rsa_modulus_bits(spki)
        && bits < 2048
    {
        warnings.push(format!(
            "Weak legacy RSA key size observed: {bits} bits (< 2048)"
        ));
    }
    if sig_cat == QuantumCategory::LegacyWeak {
        warnings.push(format!(
            "Weak legacy signature algorithm observed: {}",
            oid_label(sig_alg.oid)
        ));
    }
    if let Some(alt_s) = alt_sig_alg
        && classify_algorithm(alt_s).0 == QuantumCategory::LegacyWeak
    {
        warnings.push(format!(
            "Weak legacy alternative signature algorithm observed: {}",
            oid_label(alt_s.oid)
        ));
    }

    let has_pqc_alt = matches!(
        alt_key,
        Some((QuantumCategory::PostQuantum | QuantumCategory::Hybrid, _))
    ) || matches!(
        alt_sig,
        Some((QuantumCategory::PostQuantum | QuantumCategory::Hybrid, _))
    );

    let level = key_level
        .or(sig_level)
        .or_else(|| alt_key.and_then(|(_, l)| l))
        .or_else(|| alt_sig.and_then(|(_, l)| l));

    let category = if key_cat == QuantumCategory::LegacyWeak
        || sig_cat == QuantumCategory::LegacyWeak
    {
        QuantumCategory::LegacyWeak
    } else if key_cat == QuantumCategory::Hybrid
        || sig_cat == QuantumCategory::Hybrid
        || has_pqc_alt
    {
        QuantumCategory::Hybrid
    } else if key_cat == QuantumCategory::PostQuantum && sig_cat == QuantumCategory::PostQuantum {
        QuantumCategory::PostQuantum
    } else if key_cat == QuantumCategory::PostQuantum || sig_cat == QuantumCategory::PostQuantum {
        QuantumCategory::Hybrid
    } else if key_cat == QuantumCategory::Classical || sig_cat == QuantumCategory::Classical {
        QuantumCategory::Classical
    } else {
        QuantumCategory::Unknown
    };

    let mut summary = format_profile(category, level);
    if has_pqc_alt {
        summary.push_str(" · Catalyst dual-key");
    }
    (summary, warnings)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SctEntry {
    pub version: u8,
    pub log_id_hex: String,
    pub timestamp_utc: String,
    pub signature_algorithm: String,
    pub signature_bytes: usize,
}

const MAX_SCTS: usize = 32;

/// Decode RFC 6962 `SignedCertificateTimestampList` wrapped in a DER OCTET STRING
/// (as carried in X.509 extension 1.3.6.1.4.1.11129.2.4.2 and OCSP extension .5).
pub fn decode_sct_extension(ext_value: &[u8]) -> Result<Vec<SctEntry>, &'static str> {
    let outer = OctetString::from_der(ext_value).map_err(|_| "malformed DER OCTET STRING")?;
    decode_sct_list_bytes(outer.as_bytes())
}

pub fn decode_sct_list_bytes(bytes: &[u8]) -> Result<Vec<SctEntry>, &'static str> {
    if bytes.len() < 2 {
        return Err("SCT list too short");
    }
    let total_len = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
    if total_len == 0 || 2 + total_len != bytes.len() {
        return Err("SCT list length mismatch");
    }
    let mut cursor = 2;
    let mut entries = Vec::new();
    while cursor < bytes.len() && entries.len() < MAX_SCTS {
        if cursor + 2 > bytes.len() {
            return Err("truncated SCT length");
        }
        let sct_len = u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]) as usize;
        cursor += 2;
        if sct_len == 0 || cursor + sct_len > bytes.len() {
            return Err("truncated SCT entry");
        }
        entries.push(decode_single_sct(&bytes[cursor..cursor + sct_len])?);
        cursor += sct_len;
    }
    Ok(entries)
}

fn decode_single_sct(sct: &[u8]) -> Result<SctEntry, &'static str> {
    // version(1) + log_id(32) + timestamp(8) + ext_len(2) = 43 bytes minimum
    if sct.len() < 43 {
        return Err("SCT entry shorter than v1 header");
    }
    let version = sct[0];
    let log_id_hex = hex(&sct[1..33]);
    let timestamp_ms = u64::from_be_bytes(sct[33..41].try_into().unwrap());
    let ext_len = u16::from_be_bytes([sct[41], sct[42]]) as usize;
    let sig_offset = 43 + ext_len;
    // hash_alg(1) + sig_alg(1) + sig_len(2) = 4 bytes
    if sig_offset + 4 > sct.len() {
        return Err("truncated SCT extensions or signature header");
    }
    let sig_len = u16::from_be_bytes([sct[sig_offset + 2], sct[sig_offset + 3]]) as usize;
    if sig_offset + 4 + sig_len != sct.len() {
        return Err("SCT signature length mismatch");
    }
    let hash_alg = match sct[sig_offset] {
        0 => "none".to_owned(),
        1 => "MD5".to_owned(),
        2 => "SHA-1".to_owned(),
        3 => "SHA-224".to_owned(),
        4 => "SHA-256".to_owned(),
        5 => "SHA-384".to_owned(),
        6 => "SHA-512".to_owned(),
        other => format!("hash({other})"),
    };
    let sig_alg = match sct[sig_offset + 1] {
        0 => "anonymous".to_owned(),
        1 => "RSA".to_owned(),
        2 => "DSA".to_owned(),
        3 => "ECDSA".to_owned(),
        other => format!("sig({other})"),
    };
    Ok(SctEntry {
        version,
        log_id_hex,
        timestamp_utc: format_unix_ms_utc(timestamp_ms),
        signature_algorithm: format!("{sig_alg} with {hash_alg}"),
        signature_bytes: sig_len,
    })
}

/// Format milliseconds since Unix epoch as `YYYY-MM-DD HH:MM:SS.mmm UTC`.
fn format_unix_ms_utc(ms: u64) -> String {
    let total_secs = ms / 1000;
    let millis = ms % 1000;
    let days = (total_secs / 86_400) as i64;
    let rem = total_secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    // Howard Hinnant's civil-from-days algorithm (UTC Gregorian calendar).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }

    let mut out = String::with_capacity(28);
    let _ = write!(
        out,
        "{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02}.{millis:03} UTC"
    );
    out
}
