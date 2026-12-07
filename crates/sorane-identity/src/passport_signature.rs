// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The signatures of ePassport Passive Authentication (ICAO 9303-11/12): a CSCA's over a Document Signer certificate
//! and a DSC's over the SOD's signed attributes.
//!
//! Countries sign with RSA PKCS#1 v1.5, RSASSA-PSS or ECDSA, and an ECDSA key often carries its curve as explicit
//! domain parameters rather than a named curve (Japan's CSCAs since 2019: P-384 written out). This checks
//! - RSA PKCS#1 v1.5 and RSASSA-PSS (any salt length, MGF1 with the same hash) with SHA-1/224/256/384/512, keys of
//!   2048 to 8192 bits with an odd public exponent of at least 3, and
//! - ECDSA with SHA-1/224/256/384/512 on P-256 or P-384, named or explicit.
//!
//! Anything else (brainpool curves, BSI plain ECDSA, other hashes) is `None`: not checkable, never `Some(true)`.

use rsa::{BigUint, Pkcs1v15Sign, Pss, RsaPublicKey, pkcs1::DecodeRsaPublicKey, pkcs1::RsaPssParams, traits::PublicKeyParts};
use sha2::Digest;
use x509_cert::Certificate;
use x509_cert::der::{Decode, Encode, Tag, Tagged};
use x509_cert::spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned};

use crate::csca::{children, object_id};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hash {
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    /// The hash of a digest `AlgorithmIdentifier` OID.
    pub fn from_oid(oid: &str) -> Option<Self> {
        Some(match oid {
            "1.3.14.3.2.26" => Self::Sha1,
            "2.16.840.1.101.3.4.2.4" => Self::Sha224,
            "2.16.840.1.101.3.4.2.1" => Self::Sha256,
            "2.16.840.1.101.3.4.2.2" => Self::Sha384,
            "2.16.840.1.101.3.4.2.3" => Self::Sha512,
            _ => return None,
        })
    }

    /// The hash of a DER `AlgorithmIdentifier` (its parameters, NULL or absent, are not looked at).
    pub fn from_algorithm_der(der: &[u8]) -> Option<Self> {
        let algorithm = AlgorithmIdentifierOwned::from_der(der).ok()?;
        Self::from_oid(&algorithm.oid.to_string())
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "SHA-1",
            Self::Sha224 => "SHA-224",
            Self::Sha256 => "SHA-256",
            Self::Sha384 => "SHA-384",
            Self::Sha512 => "SHA-512",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Sha1, Self::Sha224, Self::Sha256, Self::Sha384, Self::Sha512].into_iter().find(|hash| hash.name() == name)
    }

    pub fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            Self::Sha1 => sha1::Sha1::digest(data).to_vec(),
            Self::Sha224 => sha2::Sha224::digest(data).to_vec(),
            Self::Sha256 => sha2::Sha256::digest(data).to_vec(),
            Self::Sha384 => sha2::Sha384::digest(data).to_vec(),
            Self::Sha512 => sha2::Sha512::digest(data).to_vec(),
        }
    }

    fn pkcs1v15(self) -> Pkcs1v15Sign {
        match self {
            Self::Sha1 => Pkcs1v15Sign::new::<sha1::Sha1>(),
            Self::Sha224 => Pkcs1v15Sign::new::<sha2::Sha224>(),
            Self::Sha256 => Pkcs1v15Sign::new::<sha2::Sha256>(),
            Self::Sha384 => Pkcs1v15Sign::new::<sha2::Sha384>(),
            Self::Sha512 => Pkcs1v15Sign::new::<sha2::Sha512>(),
        }
    }

    fn pss(self, salt_len: usize) -> Pss {
        match self {
            Self::Sha1 => Pss::new_with_salt::<sha1::Sha1>(salt_len),
            Self::Sha224 => Pss::new_with_salt::<sha2::Sha224>(salt_len),
            Self::Sha256 => Pss::new_with_salt::<sha2::Sha256>(salt_len),
            Self::Sha384 => Pss::new_with_salt::<sha2::Sha384>(salt_len),
            Self::Sha512 => Pss::new_with_salt::<sha2::Sha512>(salt_len),
        }
    }
}

const RSA_ENCRYPTION: &str = "1.2.840.113549.1.1.1";
const RSASSA_PSS: &str = "1.2.840.113549.1.1.10";
const MGF1: &str = "1.2.840.113549.1.1.8";
const EC_PUBLIC_KEY: &str = "1.2.840.10045.2.1";
const PRIME_FIELD: &str = "1.2.840.10045.1.1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Curve {
    P256,
    P384,
}

/// The domain parameters of a curve, big-endian hex without leading zeros (the generator uncompressed).
struct Domain {
    curve: Curve,
    oid: &'static str,
    p: &'static str,
    a: &'static str,
    b: &'static str,
    g: &'static str,
    n: &'static str,
}

const DOMAINS: [Domain; 2] = [
    Domain {
        curve: Curve::P256,
        oid: "1.2.840.10045.3.1.7",
        p: "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff",
        a: "ffffffff00000001000000000000000000000000fffffffffffffffffffffffc",
        b: "5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b",
        g: "046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5",
        n: "ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551",
    },
    Domain {
        curve: Curve::P384,
        oid: "1.3.132.0.34",
        p: "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000ffffffff",
        a: "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000fffffffc",
        b: "b3312fa7e23ee7e4988e056be3f82d19181d9c6efe8141120314088f5013875ac656398d8a2ed19d2a85c8edd3ec2aef",
        g: "04aa87ca22be8b05378eb1c71ef320ad746e1d3b628ba79b9859f741e082542a385502f25dbf55296c3a545e3872760ab73617de4a96262c6f5d9e98bf9292dc29f8f41dbd289a147ce9da3113b5f0b8c00a60b1ce1d7e819d7a431d7c90ea0e5f",
        n: "ffffffffffffffffffffffffffffffffffffffffffffffffc7634d81f4372ddf581a0db248b0a77aecec196accc52973",
    },
];

fn hex(bytes: &[u8]) -> String {
    let skip = bytes.iter().take_while(|&&b| b == 0).count();
    bytes[skip..].iter().map(|b| format!("{b:02x}")).collect()
}

/// The curve of an `id-ecPublicKey` key: a named curve, or explicit `ECParameters` (RFC 3279) equal to one.
fn curve_of(spki: &SubjectPublicKeyInfoOwned) -> Option<Curve> {
    let parameters = spki.algorithm.parameters.as_ref()?;
    if parameters.tag() == Tag::ObjectIdentifier {
        let oid = parameters.decode_as::<x509_cert::der::asn1::ObjectIdentifier>().ok()?.to_string();
        return DOMAINS.iter().find(|domain| domain.oid == oid).map(|domain| domain.curve);
    }
    if parameters.tag() != Tag::Sequence {
        return None;
    }
    // ECParameters ::= SEQUENCE { version, fieldID SEQUENCE { prime-field, p }, curve SEQUENCE { a, b, seed? },
    //                             base OCTET STRING, order INTEGER, cofactor INTEGER OPTIONAL }
    let fields = children(parameters.value()).ok()?;
    let [_version, field, curve, base, order, rest @ ..] = fields.as_slice() else { return None };
    let field = children(field.value()).ok()?;
    let [field_type, prime] = field.as_slice() else { return None };
    let curve = children(curve.value()).ok()?;
    let (Some(a), Some(b)) = (curve.first(), curve.get(1)) else { return None };
    if object_id(field_type).as_deref() != Some(PRIME_FIELD)
        || prime.tag() != Tag::Integer
        || a.tag() != Tag::OctetString
        || b.tag() != Tag::OctetString
        || base.tag() != Tag::OctetString
        || order.tag() != Tag::Integer
        || rest.first().is_some_and(|cofactor| cofactor.tag() != Tag::Integer || hex(cofactor.value()) != "01")
    {
        return None;
    }
    DOMAINS
        .iter()
        .find(|domain| {
            hex(prime.value()) == domain.p
                && hex(a.value()) == domain.a
                && hex(b.value()) == domain.b
                && hex(base.value()) == domain.g
                && hex(order.value()) == domain.n
        })
        .map(|domain| domain.curve)
}

fn rsa_key(spki: &SubjectPublicKeyInfoOwned) -> Option<RsaPublicKey> {
    if spki.algorithm.oid.to_string() != RSA_ENCRYPTION {
        return None;
    }
    let key = RsaPublicKey::from_pkcs1_der(spki.subject_public_key.as_bytes()?).ok()?;
    let e = key.e();
    ((2048..=8192).contains(&key.n().bits()) && e >= &BigUint::from(3u8) && e.to_bytes_le()[0] & 1 == 1).then_some(key)
}

/// `RSASSA-PSS-params` (RFC 4055): the hash and the salt length. The mask must be MGF1 with the same hash.
fn pss_params(algorithm: &AlgorithmIdentifierOwned) -> Option<(Hash, usize)> {
    let encoded = match &algorithm.parameters {
        Some(parameters) => Some(parameters.to_der().ok()?),
        None => None,
    };
    let params = match &encoded {
        Some(der) => RsaPssParams::from_der(der).ok()?,
        None => RsaPssParams::default(),
    };
    let hash = Hash::from_oid(&params.hash.oid.to_string())?;
    let mask_hash = params.mask_gen.parameters.as_ref().map_or(Some(Hash::Sha1), |id| Hash::from_oid(&id.oid.to_string()))?;
    let trailer_ok = matches!(params.trailer_field, rsa::pkcs1::TrailerField::BC);
    (params.mask_gen.oid.to_string() == MGF1 && mask_hash == hash && trailer_ok).then_some((hash, usize::from(params.salt_len)))
}

fn verify_ecdsa(curve: Curve, point: &[u8], prehash: &[u8], signature: &[u8]) -> Option<bool> {
    use p256::ecdsa::signature::hazmat::PrehashVerifier;
    Some(match curve {
        Curve::P256 => {
            let key = p256::ecdsa::VerifyingKey::from_sec1_bytes(point).ok()?;
            p256::ecdsa::Signature::from_der(signature).is_ok_and(|sig| key.verify_prehash(prehash, &sig).is_ok())
        }
        Curve::P384 => {
            let key = p384::ecdsa::VerifyingKey::from_sec1_bytes(point).ok()?;
            p384::ecdsa::Signature::from_der(signature).is_ok_and(|sig| key.verify_prehash(prehash, &sig).is_ok())
        }
    })
}

/// Whether `signature` by `key` over `message` is right under `algorithm`. `digest` is the hash a bare
/// `rsaEncryption` signature algorithm (CMS signer infos) signs with. `None`: the algorithm or key is not supported.
pub fn verify(
    key: &SubjectPublicKeyInfoOwned,
    algorithm: &AlgorithmIdentifierOwned,
    digest: Option<Hash>,
    message: &[u8],
    signature: &[u8],
) -> Option<bool> {
    let oid = algorithm.oid.to_string();
    let rsa_pkcs1 = match oid.as_str() {
        RSA_ENCRYPTION => Some(digest?),
        "1.2.840.113549.1.1.5" => Some(Hash::Sha1),
        "1.2.840.113549.1.1.14" => Some(Hash::Sha224),
        "1.2.840.113549.1.1.11" => Some(Hash::Sha256),
        "1.2.840.113549.1.1.12" => Some(Hash::Sha384),
        "1.2.840.113549.1.1.13" => Some(Hash::Sha512),
        _ => None,
    };
    if let Some(hash) = rsa_pkcs1 {
        let key = rsa_key(key)?;
        return Some(key.verify(hash.pkcs1v15(), &hash.digest(message), signature).is_ok());
    }
    if oid == RSASSA_PSS {
        let (hash, salt_len) = pss_params(algorithm)?;
        let key = rsa_key(key)?;
        return Some(key.verify(hash.pss(salt_len), &hash.digest(message), signature).is_ok());
    }
    let ecdsa = match oid.as_str() {
        "1.2.840.10045.4.1" => Hash::Sha1,
        "1.2.840.10045.4.3.1" => Hash::Sha224,
        "1.2.840.10045.4.3.2" => Hash::Sha256,
        "1.2.840.10045.4.3.3" => Hash::Sha384,
        "1.2.840.10045.4.3.4" => Hash::Sha512,
        _ => return None,
    };
    // RFC 5758 says the parameters are absent, but Japan's 2019 CSCA writes NULL: both are taken.
    let null_or_absent = algorithm.parameters.as_ref().is_none_or(|p| p.tag() == Tag::Null && p.value().is_empty());
    if key.algorithm.oid.to_string() != EC_PUBLIC_KEY || !null_or_absent {
        return None;
    }
    verify_ecdsa(curve_of(key)?, key.subject_public_key.as_bytes()?, &ecdsa.digest(message), signature)
}

/// Whether `issuer` signed `child` (the signature only: names, constraints and validity are the caller's).
pub fn verify_certificate(child: &Certificate, issuer: &Certificate) -> Option<bool> {
    if child.signature_algorithm != child.tbs_certificate.signature {
        return Some(false);
    }
    let tbs = child.tbs_certificate.to_der().ok()?;
    verify(
        &issuer.tbs_certificate.subject_public_key_info,
        &child.signature_algorithm,
        None,
        &tbs,
        child.signature.as_bytes()?,
    )
}

/// Whether `certificate` is valid at `unix_seconds`.
pub fn valid_at(certificate: &Certificate, unix_seconds: u64) -> bool {
    let validity = &certificate.tbs_certificate.validity;
    let (from, to) = (validity.not_before.to_unix_duration().as_secs(), validity.not_after.to_unix_duration().as_secs());
    from <= unix_seconds && unix_seconds <= to
}

/// Seconds since the Unix epoch now (the browser's clock on Wasm, where `SystemTime` is not available).
pub fn now_unix_seconds() -> u64 {
    #[cfg(target_family = "wasm")]
    {
        (js_sys::Date::now() / 1000.0) as u64
    }
    #[cfg(not(target_family = "wasm"))]
    {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::csca::CscaStore;
    use crate::csca::tests::NOW;
    use crate::passport_card::{PassiveAuth, parse_sod, verify_passive_auth};

    fn pki(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/fixtures/passport-pki/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn certificate(name: &str) -> Certificate {
        Certificate::from_der(&pki(name)).unwrap()
    }

    fn store() -> CscaStore {
        CscaStore::from_master_list(&pki("master-list-algorithms.ml")).unwrap()
    }

    fn passive_auth(sod: &str, at: u64) -> PassiveAuth {
        let (dg1, dg2) = (pki("dg1.bin"), pki("dg2.bin"));
        let sod = parse_sod(&pki(sod)).unwrap();
        assert!(sod.message_digest_matches());
        verify_passive_auth(&sod, &[(1, &dg1), (2, &dg2)], &store(), at)
    }

    const ALL_VERIFIED: PassiveAuth =
        PassiveAuth { dg_hashes_verified: Some(true), csca_chain_valid: Some(true), dsc_signature_valid: Some(true) };

    /// Japan's CSCAs since 2019 hold a P-384 key in explicit domain parameters and sign with ECDSA SHA-384.
    #[test]
    fn an_ecdsa_sod_under_a_csca_with_explicit_curve_parameters_is_verified() {
        assert_eq!(curve_of(&certificate("csca-ec.der").tbs_certificate.subject_public_key_info), Some(Curve::P384));
        assert_eq!(curve_of(&certificate("dsc-ec.der").tbs_certificate.subject_public_key_info), Some(Curve::P256));
        assert_eq!(verify_certificate(&certificate("dsc-ec.der"), &certificate("csca-ec.der")), Some(true));
        let sod = parse_sod(&pki("sod-ec.der")).unwrap();
        assert_eq!(sod.signer_digest(), Some(Hash::Sha384));
        assert_eq!(passive_auth("sod-ec.der", NOW), ALL_VERIFIED);
    }

    #[test]
    fn an_rsassa_pss_sod_under_a_pss_csca_is_verified() {
        assert_eq!(verify_certificate(&certificate("dsc-pss.der"), &certificate("csca-pss.der")), Some(true));
        assert_eq!(passive_auth("sod-pss.der", NOW), ALL_VERIFIED);
    }

    #[test]
    fn a_signature_by_another_key_or_over_other_bytes_does_not_verify() {
        // The DSC of one CSCA presented as issued by the other.
        assert_eq!(verify_certificate(&certificate("dsc-ec.der"), &certificate("csca-pss.der")), None);
        assert_eq!(verify_certificate(&certificate("dsc-pss.der"), &certificate("csca-ec.der")), None);
        for (sod, dsc) in [("sod-ec.der", "dsc-ec.der"), ("sod-pss.der", "dsc-pss.der")] {
            let parsed = parse_sod(&pki(sod)).unwrap();
            let key = certificate(dsc).tbs_certificate.subject_public_key_info;
            let algorithm = AlgorithmIdentifierOwned::from_der(parsed.signature_algorithm_der.as_ref().unwrap()).unwrap();
            let (attrs, signature) = (parsed.signed_attrs_set_der.clone().unwrap(), parsed.signature.clone().unwrap());
            let digest = parsed.signer_digest();
            assert_eq!(verify(&key, &algorithm, digest, &attrs, &signature), Some(true), "{sod}");
            let mut changed = attrs.clone();
            *changed.last_mut().unwrap() ^= 1;
            assert_eq!(verify(&key, &algorithm, digest, &changed, &signature), Some(false), "{sod}");
            let other = certificate(if dsc == "dsc-ec.der" { "csca-ec.der" } else { "csca-pss.der" });
            assert_eq!(verify(&other.tbs_certificate.subject_public_key_info, &algorithm, digest, &attrs, &signature), Some(false));
        }
    }

    #[test]
    fn explicit_parameters_of_another_curve_are_not_supported() {
        let mut key = certificate("csca-ec.der").tbs_certificate.subject_public_key_info;
        let mut der = key.algorithm.parameters.as_ref().unwrap().to_der().unwrap();
        // The last byte of the curve's `b` (the `b3312f…ec2aef` of P-384).
        let b_end = der.windows(3).position(|w| w == [0xec, 0x2a, 0xef]).unwrap() + 2;
        der[b_end] ^= 1;
        key.algorithm.parameters = Some(x509_cert::der::Any::from_der(&der).unwrap());
        assert_eq!(curve_of(&key), None);
    }

    #[test]
    fn an_expired_or_not_yet_valid_certificate_is_not_anchored() {
        let auth = passive_auth("sod-expired.der", NOW);
        assert_eq!(auth.dg_hashes_verified, Some(true));
        assert_eq!(auth.csca_chain_valid, Some(false));
        assert_eq!(auth.dsc_signature_valid, Some(false));
        // The same SOD was fine while its DSC was valid (2020-2024), but its CSCA is valid only from 2026.
        assert_eq!(passive_auth("sod-expired.der", 1_700_000_000).csca_chain_valid, Some(false));
        // Before 2026 (2025-06-01) neither csca-ec nor dsc-ec is valid yet; after 2046 both have expired.
        assert_eq!(passive_auth("sod-ec.der", 1_748_736_000).csca_chain_valid, Some(false));
        assert_eq!(passive_auth("sod-ec.der", 2_400_000_000).dsc_signature_valid, Some(false));
        assert!(valid_at(&certificate("dsc-expired.der"), 1_700_000_000));
        assert!(!valid_at(&certificate("dsc-expired.der"), NOW));
    }

    #[test]
    fn rsa_keys_with_a_bad_exponent_or_size_are_not_used() {
        assert!(rsa_key(&certificate("dsc-pss.der").tbs_certificate.subject_public_key_info).is_some());
        assert!(rsa_key(&certificate("dsc-ec.der").tbs_certificate.subject_public_key_info).is_none());
    }

    /// Japan's CSCAs in the bundled list (ECDSA P-384 with explicit parameters, one with NULL signature parameters,
    /// RSASSA-PSS 4096-bit, and the link certificates between them) are each signed by one of them.
    #[test]
    fn every_japanese_csca_of_the_bundled_list_verifies() {
        let japan: Vec<Certificate> = crate::csca::tests::bundled_ders()
            .into_iter()
            .filter_map(|der| Certificate::from_der(&der).ok())
            .filter(|c| c.tbs_certificate.subject.to_string().contains("C=JP"))
            .collect();
        assert!(japan.len() >= 8, "{}", japan.len());
        for child in &japan {
            assert!(
                japan.iter().any(|issuer| child.tbs_certificate.issuer == issuer.tbs_certificate.subject
                    && verify_certificate(child, issuer) == Some(true)),
                "{:?}",
                child.tbs_certificate.validity
            );
        }
    }
}
