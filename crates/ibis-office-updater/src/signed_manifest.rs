// SPDX-License-Identifier: AGPL-3.0-only
//! Verification of an exact-byte Ed25519 signed update manifest.
//!
//! The trust key is supplied by the application, never by the manifest.
//! Callers must use a fixed HTTPS origin for artifact names and must not run
//! downloaded code until `verify_artifact` succeeds and platform checks pass.

use ring::{digest, signature};
use serde::Deserialize;
use std::io::Read;

const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_LIFETIME: u64 = 31 * 24 * 60 * 60;
const MAX_ARTIFACT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestSignatureAlg {
    Ed25519,
    MlDsa65,
    Ed25519MlDsa65,
    SlhDsaSha2_128f,
    SlhDsaSha2_256f,
    FnDsa512,
    Ed25519SlhDsaSha2_128f,
    Ed25519FnDsa512,
}

impl ManifestSignatureAlg {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ed25519 => "ed25519",
            Self::MlDsa65 => "ml-dsa-65",
            Self::Ed25519MlDsa65 => "ed25519+ml-dsa-65",
            Self::SlhDsaSha2_128f => "slh-dsa-sha2-128f",
            Self::SlhDsaSha2_256f => "slh-dsa-sha2-256f",
            Self::FnDsa512 => "fn-dsa-512",
            Self::Ed25519SlhDsaSha2_128f => "ed25519+slh-dsa-sha2-128f",
            Self::Ed25519FnDsa512 => "ed25519+fn-dsa-512",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "ed25519" => Some(Self::Ed25519),
            "ml-dsa-65" => Some(Self::MlDsa65),
            "ed25519+ml-dsa-65" => Some(Self::Ed25519MlDsa65),
            "slh-dsa-sha2-128f" => Some(Self::SlhDsaSha2_128f),
            "slh-dsa-sha2-256f" => Some(Self::SlhDsaSha2_256f),
            "fn-dsa-512" => Some(Self::FnDsa512),
            "ed25519+slh-dsa-sha2-128f" => Some(Self::Ed25519SlhDsaSha2_128f),
            "ed25519+fn-dsa-512" => Some(Self::Ed25519FnDsa512),
            _ => None,
        }
    }
}

const ED25519_PUBKEY_LEN: usize = 32;
const ED25519_SIG_LEN: usize = 64;
const MLDSA65_PUBKEY_LEN: usize = 1952;
const MLDSA65_SIG_LEN: usize = 3309;
const SLHDSA128F_PUBKEY_LEN: usize = 32;
const SLHDSA128F_SIG_LEN: usize = 17088;
const SLHDSA256F_PUBKEY_LEN: usize = 64;
const SLHDSA256F_SIG_LEN: usize = 49856;
const FNDSA512_PUBKEY_LEN: usize = fn_dsa::vrfy_key_size(fn_dsa::FN_DSA_LOGN_512);
const FNDSA512_MAX_SIG_LEN: usize = fn_dsa::signature_size(fn_dsa::FN_DSA_LOGN_512);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    #[serde(default)]
    pub alg: Option<String>,
    pub product: String,
    pub channel: String,
    pub version: String,
    pub issued_at: u64,
    pub expires_at: u64,
    pub artifacts: Vec<Artifact>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub target: String,
    pub filename: String,
    pub size: u64,
    pub sha256: String,
}

pub(crate) fn safe_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 180
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn verify_ed25519(bytes: &[u8], sig: &[u8], public_key: &[u8]) -> Result<(), &'static str> {
    if sig.len() != ED25519_SIG_LEN || public_key.len() != ED25519_PUBKEY_LEN {
        return Err("invalid metadata size");
    }
    signature::UnparsedPublicKey::new(&signature::ED25519, public_key)
        .verify(bytes, sig)
        .map_err(|_| "invalid manifest signature")
}

fn verify_mldsa65(bytes: &[u8], sig: &[u8], public_key: &[u8]) -> Result<(), &'static str> {
    if sig.len() != MLDSA65_SIG_LEN || public_key.len() != MLDSA65_PUBKEY_LEN {
        return Err("invalid metadata size");
    }
    let encoded = public_key
        .try_into()
        .map_err(|_| "invalid metadata size")?;
    let key = ml_dsa::VerifyingKey::<ml_dsa::MlDsa65>::decode(&encoded);
    let parsed_sig =
        ml_dsa::Signature::<ml_dsa::MlDsa65>::try_from(sig).map_err(|_| "invalid metadata size")?;
    if key.verify_with_context(bytes, b"", &parsed_sig) {
        Ok(())
    } else {
        Err("invalid manifest signature")
    }
}

fn verify_slhdsa<P: slh_dsa::ParameterSet>(
    bytes: &[u8],
    sig: &[u8],
    public_key: &[u8],
    expected_pk_len: usize,
    expected_sig_len: usize,
) -> Result<(), &'static str> {
    if sig.len() != expected_sig_len || public_key.len() != expected_pk_len {
        return Err("invalid metadata size");
    }
    let key =
        slh_dsa::VerifyingKey::<P>::try_from(public_key).map_err(|_| "invalid metadata size")?;
    let parsed_sig =
        slh_dsa::Signature::<P>::try_from(sig).map_err(|_| "invalid metadata size")?;
    key.try_verify_with_context(bytes, b"", &parsed_sig)
        .map_err(|_| "invalid manifest signature")
}

fn verify_fndsa512(bytes: &[u8], sig: &[u8], public_key: &[u8]) -> Result<(), &'static str> {
    use fn_dsa::{DOMAIN_NONE, HASH_ID_RAW, VerifyingKey, VerifyingKeyStandard};
    if public_key.len() != FNDSA512_PUBKEY_LEN || sig.is_empty() || sig.len() > FNDSA512_MAX_SIG_LEN
    {
        return Err("invalid metadata size");
    }
    let Some(vk) = VerifyingKeyStandard::decode(public_key) else {
        return Err("invalid metadata size");
    };
    if vk.verify(sig, &DOMAIN_NONE, &HASH_ID_RAW, bytes) {
        Ok(())
    } else {
        Err("invalid manifest signature")
    }
}

/// Verify signature and policy before exposing any release information.
/// `now` is Unix time in seconds; an incorrect system clock fails closed.
pub fn verify_manifest(
    bytes: &[u8],
    sig: &[u8],
    public_key: &[u8],
    now: u64,
) -> Result<Manifest, &'static str> {
    verify_manifest_with_alg(bytes, sig, public_key, ManifestSignatureAlg::Ed25519, now)
}

/// Verify signature with an explicit signature algorithm (classical, PQC, or hybrid)
/// and policy before exposing any release information.
/// `now` is Unix time in seconds; an incorrect system clock fails closed.
pub fn verify_manifest_with_alg(
    bytes: &[u8],
    sig: &[u8],
    public_key: &[u8],
    alg: ManifestSignatureAlg,
    now: u64,
) -> Result<Manifest, &'static str> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err("invalid metadata size");
    }
    match alg {
        ManifestSignatureAlg::Ed25519 => verify_ed25519(bytes, sig, public_key)?,
        ManifestSignatureAlg::MlDsa65 => verify_mldsa65(bytes, sig, public_key)?,
        ManifestSignatureAlg::Ed25519MlDsa65 => {
            if sig.len() != ED25519_SIG_LEN + MLDSA65_SIG_LEN
                || public_key.len() != ED25519_PUBKEY_LEN + MLDSA65_PUBKEY_LEN
            {
                return Err("invalid metadata size");
            }
            verify_ed25519(
                bytes,
                &sig[..ED25519_SIG_LEN],
                &public_key[..ED25519_PUBKEY_LEN],
            )?;
            verify_mldsa65(
                bytes,
                &sig[ED25519_SIG_LEN..],
                &public_key[ED25519_PUBKEY_LEN..],
            )?;
        }
        ManifestSignatureAlg::SlhDsaSha2_128f => verify_slhdsa::<slh_dsa::Sha2_128f>(
            bytes,
            sig,
            public_key,
            SLHDSA128F_PUBKEY_LEN,
            SLHDSA128F_SIG_LEN,
        )?,
        ManifestSignatureAlg::SlhDsaSha2_256f => verify_slhdsa::<slh_dsa::Sha2_256f>(
            bytes,
            sig,
            public_key,
            SLHDSA256F_PUBKEY_LEN,
            SLHDSA256F_SIG_LEN,
        )?,
        ManifestSignatureAlg::FnDsa512 => verify_fndsa512(bytes, sig, public_key)?,
        ManifestSignatureAlg::Ed25519SlhDsaSha2_128f => {
            if sig.len() != ED25519_SIG_LEN + SLHDSA128F_SIG_LEN
                || public_key.len() != ED25519_PUBKEY_LEN + SLHDSA128F_PUBKEY_LEN
            {
                return Err("invalid metadata size");
            }
            verify_ed25519(
                bytes,
                &sig[..ED25519_SIG_LEN],
                &public_key[..ED25519_PUBKEY_LEN],
            )?;
            verify_slhdsa::<slh_dsa::Sha2_128f>(
                bytes,
                &sig[ED25519_SIG_LEN..],
                &public_key[ED25519_PUBKEY_LEN..],
                SLHDSA128F_PUBKEY_LEN,
                SLHDSA128F_SIG_LEN,
            )?;
        }
        ManifestSignatureAlg::Ed25519FnDsa512 => {
            if sig.len() <= ED25519_SIG_LEN
                || public_key.len() != ED25519_PUBKEY_LEN + FNDSA512_PUBKEY_LEN
            {
                return Err("invalid metadata size");
            }
            verify_ed25519(
                bytes,
                &sig[..ED25519_SIG_LEN],
                &public_key[..ED25519_PUBKEY_LEN],
            )?;
            verify_fndsa512(
                bytes,
                &sig[ED25519_SIG_LEN..],
                &public_key[ED25519_PUBKEY_LEN..],
            )?;
        }
    }
    let m: Manifest = serde_json::from_slice(bytes).map_err(|_| "invalid manifest")?;
    if let Some(declared_alg) = m.alg.as_deref() {
        if declared_alg != alg.as_str() {
            return Err("manifest algorithm mismatch");
        }
    }
    if m.schema != 1
        || m.product != "Sorane Docs"
        || m.channel != "stable"
        || !crate::version::valid(&m.version)
    {
        return Err("unexpected release identity");
    }
    if m.issued_at > now
        || m.expires_at <= now
        || m.expires_at <= m.issued_at
        || m.expires_at - m.issued_at > MAX_LIFETIME
    {
        return Err("invalid or expired release metadata");
    }
    if m.artifacts.is_empty() || m.artifacts.len() > 16 {
        return Err("invalid artifact count");
    }
    let mut targets = std::collections::HashSet::new();
    let mut filenames = std::collections::HashSet::new();
    for a in &m.artifacts {
        if !matches!(
            a.target.as_str(),
            "macos-arm64"
                | "macos-x64"
                | "windows-x64"
                | "linux-x64-appimage"
                | "linux-arm64-appimage"
        ) || !targets.insert(a.target.as_str())
            || !filenames.insert(a.filename.as_str())
            || !safe_filename(&a.filename)
            || a.size == 0
            || a.size > MAX_ARTIFACT_BYTES
            || a.sha256.len() != 64
            || !a
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("invalid artifact metadata");
        }
    }
    Ok(m)
}

impl Manifest {
    pub fn artifact(&self, target: &str) -> Option<&Artifact> {
        self.artifacts.iter().find(|a| a.target == target)
    }
}

/// Bound both metadata and artifact downloads even when a server omits
/// Content-Length (older curl versions do not enforce --max-filesize then).
pub fn copy_bounded(
    mut input: impl std::io::Read,
    mut output: impl std::io::Write,
    limit: u64,
) -> Result<(), String> {
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            return Ok(());
        }
        total = total
            .checked_add(count as u64)
            .ok_or("download too large")?;
        if total > limit {
            return Err("download exceeded size limit".into());
        }
        output
            .write_all(&buffer[..count])
            .map_err(|e| e.to_string())?;
    }
}

/// Verify the entire downloaded file, including its signed length, before use.
pub fn verify_artifact(a: &Artifact, mut reader: impl Read) -> Result<(), &'static str> {
    let mut ctx = digest::Context::new(&digest::SHA256);
    let mut size = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|_| "artifact read failed")?;
        if n == 0 {
            break;
        }
        size = size.checked_add(n as u64).ok_or("artifact too large")?;
        if size > a.size {
            return Err("artifact length mismatch");
        }
        ctx.update(&buf[..n]);
    }
    if size != a.size {
        return Err("artifact length mismatch");
    }
    let actual: String = ctx
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != a.sha256 {
        return Err("artifact hash mismatch");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn key() -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap()
    }
    fn manifest() -> String {
        r#"{"schema":1,"product":"Sorane Docs","channel":"stable","version":"1.2.3","issued_at":1000,"expires_at":2000,"artifacts":[{"target":"linux-x64-appimage","filename":"Sorane-1.2.3.AppImage","size":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]}"#.into()
    }
    fn verify(text: &str, now: u64) -> Result<Manifest, &'static str> {
        let k = key();
        verify_manifest(
            text.as_bytes(),
            k.sign(text.as_bytes()).as_ref(),
            k.public_key().as_ref(),
            now,
        )
    }
    #[test]
    fn bounded_copy_rejects_more_than_limit() {
        let mut output = Vec::new();
        assert!(copy_bounded(&b"abc"[..], &mut output, 3).is_ok());
        assert_eq!(output, b"abc");
        let mut output = Vec::new();
        assert!(copy_bounded(&b"abcd"[..], &mut output, 3).is_err());
        assert!(output.len() <= 3);
    }
    #[test]
    fn verifies_signed_metadata_and_actual_bytes() {
        let m = verify(&manifest(), 1500).unwrap();
        let a = m.artifact("linux-x64-appimage").unwrap();
        assert!(verify_artifact(a, &b"abc"[..]).is_ok());
        assert!(verify_artifact(a, &b"abd"[..]).is_err());
        assert!(verify_artifact(a, &b"abcd"[..]).is_err());
        assert!(verify_artifact(a, &b"ab"[..]).is_err());
        assert!(m.artifact("windows-x64").is_none());
    }
    #[test]
    fn rejects_tampering_wrong_key_and_expiry() {
        let k = key();
        let m = manifest();
        let sig = k.sign(m.as_bytes());
        assert!(
            verify_manifest(
                m.replace("1.2.3", "1.2.4").as_bytes(),
                sig.as_ref(),
                k.public_key().as_ref(),
                1500
            )
            .is_err()
        );
        assert!(verify_manifest(m.as_bytes(), sig.as_ref(), &[8u8; 32], 1500).is_err());
        assert!(verify(&m, 2000).is_err());
        assert!(verify(&m, 999).is_err());
        assert!(verify(&m.replace("2000", "9999999"), 1500).is_err());
    }
    #[test]
    fn rejects_signed_unsafe_or_ambiguous_metadata() {
        let m = manifest();
        for bad in [
            m.replace("Sorane-1.2.3.AppImage", "../evil"),
            m.replace("stable", "beta"),
            m.replace("1.2.3", "../x"),
            m.replace("linux-x64-appimage", "linux-x64-flatpak"),
            m.replace("\"schema\":1", "\"schema\":1,\"schema\":1"),
            m.replace("\"size\":3", "\"size\":3,\"other\":1"),
        ] {
            assert!(verify(&bad, 1500).is_err(), "{bad}");
        }
    }
    #[test]
    fn rejects_duplicate_artifact_names_across_targets() {
        let mut json: serde_json::Value = serde_json::from_str(&manifest()).unwrap();
        let mut second = json["artifacts"][0].clone();
        second["target"] = "windows-x64".into();
        json["artifacts"].as_array_mut().unwrap().push(second);
        assert!(verify(&json.to_string(), 1500).is_err());
    }
    /// Optional cross-tool test: set SORANE_TEST_OPENSSL to an OpenSSL 3 binary.
    #[test]
    fn signer_output_interoperates_with_verifier() {
        let Some(openssl) = std::env::var_os("SORANE_TEST_OPENSSL") else {
            return;
        };
        use std::process::Command;
        let root = std::env::temp_dir().join(format!("sorane-signer-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let key = root.join("key.pem");
        let public = root.join("public.der");
        let payload = root.join("fixture.AppImage");
        let out = root.join("out");
        std::fs::write(&payload, b"abc").unwrap();
        assert!(
            Command::new(&openssl)
                .args(["genpkey", "-algorithm", "Ed25519", "-out"])
                .arg(&key)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new(&openssl)
                .args(["pkey", "-in"])
                .arg(&key)
                .args(["-pubout", "-outform", "DER", "-out"])
                .arg(&public)
                .status()
                .unwrap()
                .success()
        );
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/sorane-update-manifest.py");
        assert!(
            Command::new("python3")
                .arg(script)
                .arg("--openssl")
                .arg(&openssl)
                .args(["--version", "1.2.3", "--private-key"])
                .arg(&key)
                .arg("--out")
                .arg(&out)
                .arg(format!("linux-x64-appimage={}", payload.display()))
                .status()
                .unwrap()
                .success()
        );
        let der = std::fs::read(public).unwrap();
        assert_eq!(
            &der[..12],
            &[
                0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00
            ]
        );
        let sig_hex = std::fs::read_to_string(out.join("sorane-update.json.sig")).unwrap();
        let sig: Vec<u8> = sig_hex
            .trim()
            .as_bytes()
            .chunks_exact(2)
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
            .collect();
        let data = std::fs::read(out.join("sorane-update.json")).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let m = verify_manifest(&data, &sig, &der[12..], now).unwrap();
        verify_artifact(m.artifact("linux-x64-appimage").unwrap(), &b"abc"[..]).unwrap();
        std::fs::copy(&payload, out.join("fixture.AppImage")).unwrap();
        let public_key: [u8; 32] = der[12..].try_into().unwrap();
        assert!(
            crate::release_candidate::verify_directory(
                &out,
                &public_key,
                now,
                &["linux-x64-appimage"]
            )
            .is_ok()
        );
        std::fs::write(out.join("fixture.AppImage"), b"abd").unwrap();
        assert!(
            crate::release_candidate::verify_directory(
                &out,
                &public_key,
                now,
                &["linux-x64-appimage"]
            )
            .is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn verifies_mldsa65_and_hybrid_ed25519_mldsa65_and_rejects_downgrade() {
        use ml_dsa::signature::Signer as _;
        use ml_dsa::{Keypair, MlDsa65, Seed, SigningKey};

        let ed = key();
        let seed = Seed::from([9u8; 32]);
        let sk = SigningKey::<MlDsa65>::from_seed(&seed);
        let pq_pub = sk.verifying_key().encode();
        assert_eq!(pq_pub.len(), MLDSA65_PUBKEY_LEN);

        let raw_manifest = manifest();
        let pq_sig = sk.sign(raw_manifest.as_bytes()).encode();
        assert_eq!(pq_sig.len(), MLDSA65_SIG_LEN);

        // Pure ML-DSA-65
        let m = verify_manifest_with_alg(
            raw_manifest.as_bytes(),
            &pq_sig,
            &pq_pub,
            ManifestSignatureAlg::MlDsa65,
            1500,
        )
        .unwrap();
        assert_eq!(m.version, "1.2.3");

        // Tampered ML-DSA-65 fails
        let mut bad_pq_sig = pq_sig.clone();
        bad_pq_sig[0] ^= 0x01;
        assert!(
            verify_manifest_with_alg(
                raw_manifest.as_bytes(),
                &bad_pq_sig,
                &pq_pub,
                ManifestSignatureAlg::MlDsa65,
                1500,
            )
            .is_err()
        );

        // Hybrid Ed25519+ML-DSA-65 with explicit alg in manifest
        let hybrid_manifest = raw_manifest.replacen(
            r#""schema":1,"#,
            r#""schema":1,"alg":"ed25519+ml-dsa-65","#,
            1,
        );
        let ed_sig = ed.sign(hybrid_manifest.as_bytes());
        let pq_hybrid_sig = sk.sign(hybrid_manifest.as_bytes()).encode();

        let mut hybrid_pub = Vec::with_capacity(ED25519_PUBKEY_LEN + MLDSA65_PUBKEY_LEN);
        hybrid_pub.extend_from_slice(ed.public_key().as_ref());
        hybrid_pub.extend_from_slice(&pq_pub);

        let mut hybrid_sig = Vec::with_capacity(ED25519_SIG_LEN + MLDSA65_SIG_LEN);
        hybrid_sig.extend_from_slice(ed_sig.as_ref());
        hybrid_sig.extend_from_slice(&pq_hybrid_sig);

        let verified = verify_manifest_with_alg(
            hybrid_manifest.as_bytes(),
            &hybrid_sig,
            &hybrid_pub,
            ManifestSignatureAlg::Ed25519MlDsa65,
            1500,
        )
        .unwrap();
        assert_eq!(verified.alg.as_deref(), Some("ed25519+ml-dsa-65"));

        // Corrupting either half of hybrid signature fails
        let mut bad_ed_half = hybrid_sig.clone();
        bad_ed_half[0] ^= 0x01;
        assert!(
            verify_manifest_with_alg(
                hybrid_manifest.as_bytes(),
                &bad_ed_half,
                &hybrid_pub,
                ManifestSignatureAlg::Ed25519MlDsa65,
                1500,
            )
            .is_err()
        );

        let mut bad_pq_half = hybrid_sig.clone();
        bad_pq_half[ED25519_SIG_LEN] ^= 0x01;
        assert!(
            verify_manifest_with_alg(
                hybrid_manifest.as_bytes(),
                &bad_pq_half,
                &hybrid_pub,
                ManifestSignatureAlg::Ed25519MlDsa65,
                1500,
            )
            .is_err()
        );

        // Downgrade / alg mismatch: Ed25519 signature over a manifest declaring ed25519+ml-dsa-65 fails
        assert_eq!(
            verify_manifest(
                hybrid_manifest.as_bytes(),
                ed_sig.as_ref(),
                ed.public_key().as_ref(),
                1500,
            )
            .unwrap_err(),
            "manifest algorithm mismatch"
        );
    }

    #[test]
    fn verifies_slhdsa_and_fndsa_and_hybrids() {
        use fn_dsa::{
            DOMAIN_NONE, FN_DSA_LOGN_512, HASH_ID_RAW, KeyPairGenerator, KeyPairGeneratorStandard,
            SigningKey as _, SigningKeyStandard, VerifyingKey as _, sign_key_size, signature_size,
            vrfy_key_size,
        };
        use rand_chacha::ChaCha20Rng;
        use rand_chacha::rand_core::SeedableRng;
        use slh_dsa::signature::{Keypair as _, Signer as _};

        let ed = key();
        let raw_manifest = manifest();

        // 1. SLH-DSA-SHA2-128f (pure + Ed25519 hybrid)
        let slh_sk =
            slh_dsa::SigningKey::<slh_dsa::Sha2_128f>::slh_keygen_internal(&[1u8; 16], &[2u8; 16], &[3u8; 16]);
        let slh_pub = slh_sk.verifying_key().to_bytes();
        let slh_sig = slh_sk.sign(raw_manifest.as_bytes()).to_bytes();

        let m_slh = verify_manifest_with_alg(
            raw_manifest.as_bytes(),
            &slh_sig,
            &slh_pub,
            ManifestSignatureAlg::SlhDsaSha2_128f,
            1500,
        )
        .unwrap();
        assert_eq!(m_slh.version, "1.2.3");

        let slh_hybrid_manifest = raw_manifest.replacen(
            r#""schema":1,"#,
            r#""schema":1,"alg":"ed25519+slh-dsa-sha2-128f","#,
            1,
        );
        let ed_sig_slh = ed.sign(slh_hybrid_manifest.as_bytes());
        let slh_hybrid_sig = slh_sk.sign(slh_hybrid_manifest.as_bytes()).to_bytes();

        let mut hybrid_slh_pub = Vec::with_capacity(ED25519_PUBKEY_LEN + SLHDSA128F_PUBKEY_LEN);
        hybrid_slh_pub.extend_from_slice(ed.public_key().as_ref());
        hybrid_slh_pub.extend_from_slice(&slh_pub);

        let mut hybrid_slh_sig = Vec::with_capacity(ED25519_SIG_LEN + SLHDSA128F_SIG_LEN);
        hybrid_slh_sig.extend_from_slice(ed_sig_slh.as_ref());
        hybrid_slh_sig.extend_from_slice(&slh_hybrid_sig);

        let verified_slh = verify_manifest_with_alg(
            slh_hybrid_manifest.as_bytes(),
            &hybrid_slh_sig,
            &hybrid_slh_pub,
            ManifestSignatureAlg::Ed25519SlhDsaSha2_128f,
            1500,
        )
        .unwrap();
        assert_eq!(verified_slh.alg.as_deref(), Some("ed25519+slh-dsa-sha2-128f"));

        let mut bad_slh_half = hybrid_slh_sig.clone();
        bad_slh_half[ED25519_SIG_LEN] ^= 0x01;
        assert!(
            verify_manifest_with_alg(
                slh_hybrid_manifest.as_bytes(),
                &bad_slh_half,
                &hybrid_slh_pub,
                ManifestSignatureAlg::Ed25519SlhDsaSha2_128f,
                1500,
            )
            .is_err()
        );

        // 2. FN-DSA-512 (pure + Ed25519 hybrid)
        let mut rng = ChaCha20Rng::from_seed([11u8; 32]);
        let mut kgen = KeyPairGeneratorStandard::default();
        let mut fn_sk_buf = vec![0u8; sign_key_size(FN_DSA_LOGN_512)];
        let mut fn_pk_buf = vec![0u8; vrfy_key_size(FN_DSA_LOGN_512)];
        kgen.keygen(FN_DSA_LOGN_512, &mut rng, &mut fn_sk_buf, &mut fn_pk_buf);
        let mut fn_sk = SigningKeyStandard::decode(&fn_sk_buf).unwrap();

        let mut fn_sig = vec![0u8; signature_size(FN_DSA_LOGN_512)];
        fn_sk.sign(&mut rng, &DOMAIN_NONE, &HASH_ID_RAW, raw_manifest.as_bytes(), &mut fn_sig);

        let m_fn = verify_manifest_with_alg(
            raw_manifest.as_bytes(),
            &fn_sig,
            &fn_pk_buf,
            ManifestSignatureAlg::FnDsa512,
            1500,
        )
        .unwrap();
        assert_eq!(m_fn.version, "1.2.3");

        let fn_hybrid_manifest = raw_manifest.replacen(
            r#""schema":1,"#,
            r#""schema":1,"alg":"ed25519+fn-dsa-512","#,
            1,
        );
        let ed_sig_fn = ed.sign(fn_hybrid_manifest.as_bytes());
        let mut fn_hybrid_sig = vec![0u8; signature_size(FN_DSA_LOGN_512)];
        fn_sk.sign(
            &mut rng,
            &DOMAIN_NONE,
            &HASH_ID_RAW,
            fn_hybrid_manifest.as_bytes(),
            &mut fn_hybrid_sig,
        );

        let mut hybrid_fn_pub = Vec::with_capacity(ED25519_PUBKEY_LEN + FNDSA512_PUBKEY_LEN);
        hybrid_fn_pub.extend_from_slice(ed.public_key().as_ref());
        hybrid_fn_pub.extend_from_slice(&fn_pk_buf);

        let mut hybrid_fn_sig = Vec::with_capacity(ED25519_SIG_LEN + fn_hybrid_sig.len());
        hybrid_fn_sig.extend_from_slice(ed_sig_fn.as_ref());
        hybrid_fn_sig.extend_from_slice(&fn_hybrid_sig);

        let verified_fn = verify_manifest_with_alg(
            fn_hybrid_manifest.as_bytes(),
            &hybrid_fn_sig,
            &hybrid_fn_pub,
            ManifestSignatureAlg::Ed25519FnDsa512,
            1500,
        )
        .unwrap();
        assert_eq!(verified_fn.alg.as_deref(), Some("ed25519+fn-dsa-512"));

        let mut bad_fn_half = hybrid_fn_sig.clone();
        bad_fn_half[ED25519_SIG_LEN] ^= 0x01;
        assert!(
            verify_manifest_with_alg(
                fn_hybrid_manifest.as_bytes(),
                &bad_fn_half,
                &hybrid_fn_pub,
                ManifestSignatureAlg::Ed25519FnDsa512,
                1500,
            )
            .is_err()
        );
    }
}
