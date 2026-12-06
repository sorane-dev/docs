// SPDX-License-Identifier: AGPL-3.0-only
//! Local, read-only inspection of public PKI documents.

mod asn1;
mod attestation;
mod crypto_profile;
mod keys;
mod objects;
mod trusted_list;

use std::fmt::Write;
use std::path::Path;

use base64::{Engine, engine::general_purpose::STANDARD};
use der::asn1::ObjectIdentifier;
use serde::{Deserialize, Serialize};

use crate::structured_preview::{
    CalloutTone, Preview, PreviewBlock, PreviewSummary, TableCellValue, ValueKind,
};

pub const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_TRUST_LIST_BYTES: usize = 8 * 1024 * 1024;
pub const EXTENSIONS: &[&str] = &[
    "cer",
    "crt",
    "der",
    "pem",
    "crl",
    "ocsp",
    "orq",
    "ors",
    "p7b",
    "p7c",
    "p7s",
    "p7m",
    "cms",
    "tsq",
    "tsr",
    "tst",
    "csr",
    "req",
    "asn1",
    "acrobatsecuritysettings",
    "sigstore",
    "intoto",
    "jwk",
    "jwks",
    "pub",
    "asc",
    "pgp",
    "gpg",
    "sig",
];

const MAX_ROWS: usize = 50;
const MAX_PEM_BLOCKS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Certificate,
    Crl,
    OcspRequest,
    OcspResponse,
    Cms,
    TimestampRequest,
    TimestampResponse,
    TimestampToken,
    CertificateRequest,
    PublicKey,
    TrustedList,
    AdobeTrustList,
    SigstoreBundle,
    InTotoAttestation,
    JwkSet,
    SshKey,
    SshCertificate,
    SshSignature,
    OpenPgpPublicKey,
    OpenPgpSignature,
    OpenPgpMessage,
    Asn1,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Certificate => "X.509 certificate",
            Self::Crl => "Certificate revocation list (CRL)",
            Self::OcspRequest => "OCSP request",
            Self::OcspResponse => "OCSP response",
            Self::Cms => "CMS / PKCS #7",
            Self::TimestampRequest => "Time-stamp request (RFC 3161)",
            Self::TimestampResponse => "Time-stamp response (RFC 3161)",
            Self::TimestampToken => "Time-stamp token (RFC 3161)",
            Self::CertificateRequest => "Certificate signing request (PKCS #10)",
            Self::PublicKey => "Public key (SubjectPublicKeyInfo)",
            Self::TrustedList => "ETSI Trusted List",
            Self::AdobeTrustList => "Adobe trust list",
            Self::SigstoreBundle => "Sigstore Bundle",
            Self::InTotoAttestation => "in-toto Attestation",
            Self::JwkSet => "JSON Web Key (JWK / JWKS)",
            Self::SshKey => "OpenSSH public key",
            Self::SshCertificate => "OpenSSH certificate",
            Self::SshSignature => "OpenSSH detached signature (SSHSIG)",
            Self::OpenPgpPublicKey => "OpenPGP public key",
            Self::OpenPgpSignature => "OpenPGP signature",
            Self::OpenPgpMessage => "OpenPGP encrypted message",
            Self::Asn1 => "ASN.1 (BER / DER)",
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Certificate => &["cer", "crt", "der", "pem"],
            Self::Crl => &["crl", "der", "pem"],
            Self::OcspRequest => &["ocsp", "orq", "der"],
            Self::OcspResponse => &["ocsp", "ors", "der"],
            Self::Cms => &["p7b", "p7c", "p7s", "p7m", "cms", "der", "pem"],
            Self::TimestampRequest => &["tsq", "der"],
            Self::TimestampResponse => &["tsr", "der"],
            Self::TimestampToken => &["tst", "tsr", "cms", "der", "pem"],
            Self::CertificateRequest => &["csr", "req", "pem", "der"],
            Self::PublicKey => &["pub", "pem", "der"],
            Self::TrustedList => &["xml"],
            Self::AdobeTrustList => &["xml", "acrobatsecuritysettings"],
            Self::SigstoreBundle => &["sigstore", "json", "jsonl"],
            Self::InTotoAttestation => &["intoto", "json", "jsonl"],
            Self::JwkSet => &["jwk", "jwks", "json"],
            Self::SshKey => &["pub"],
            Self::SshCertificate => &["pub"],
            Self::SshSignature => &["sig"],
            Self::OpenPgpPublicKey => &["asc", "pgp", "gpg"],
            Self::OpenPgpSignature => &["asc", "sig", "pgp"],
            Self::OpenPgpMessage => &["gpg", "pgp", "asc"],
            Self::Asn1 => &[],
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Inspection {
    pub byte_size: usize,
    pub file_offsets: bool,
    pub warnings: Vec<String>,
    pub objects: Vec<Object>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Object {
    pub kind: Kind,
    pub source: String,
    pub byte_size: usize,
    pub fields: Vec<(String, String)>,
    pub tables: Vec<Table>,
    pub warnings: Vec<String>,
    pub asn1: Option<asn1::Tree>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trust_paths: Vec<TrustPath>,
    /// Embedded objects use offsets relative to the separately decoded payload.
    pub embedded: Vec<Object>,
}

impl Object {
    fn new(kind: Kind, source: impl Into<String>, byte_size: usize) -> Self {
        Self {
            kind,
            source: source.into(),
            byte_size,
            fields: Vec::new(),
            tables: Vec::new(),
            warnings: Vec::new(),
            asn1: None,
            trust_paths: Vec::new(),
            embedded: Vec::new(),
        }
    }

    fn field(&mut self, label: impl Into<String>, value: impl std::fmt::Display) {
        self.fields.push((label.into(), short(&value.to_string())));
    }

    fn table(&mut self, title: &'static str, headers: &[&'static str], total: usize) -> &mut Table {
        self.tables.push(Table {
            title,
            headers: headers.to_vec(),
            total,
            start: 0,
            rows: Vec::new(),
        });
        self.tables.last_mut().expect("table was just added")
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Table {
    pub title: &'static str,
    pub headers: Vec<&'static str>,
    pub total: usize,
    pub start: usize,
    pub rows: Vec<Vec<String>>,
}

/// A path of declarations in the imported list. SHA-256 identifies the
/// certificate across paths without implying a certification path.
#[derive(Clone, Debug, Serialize)]
pub struct TrustPath {
    pub steps: Vec<String>,
    pub certificates: Vec<TrustCertificate>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TrustCertificate {
    pub subject: String,
    pub sha256: String,
    /// Index of the decoded certificate in this report's embedded objects.
    pub embedded: usize,
}

pub fn inspect_trust_list(
    data: &[u8],
    filename: Option<&str>,
    query: &str,
    page: usize,
) -> Result<Option<Inspection>, String> {
    let start = page
        .checked_sub(1)
        .and_then(|index| index.checked_mul(MAX_ROWS))
        .ok_or("Enter a positive trust-list page number")?;
    if query.chars().count() > 256 {
        return Err("Trust-list search accepts up to 256 characters".into());
    }
    if is_adobe_package(data, filename) {
        return inspect_adobe_attachment(data, query, start).map(Some);
    }
    if !looks_like_trust_list(data) {
        return Ok(None);
    }
    Ok(
        trusted_list::inspect(data, query, start)?.map(|object| Inspection {
            byte_size: data.len(),
            file_offsets: false,
            warnings: Vec::new(),
            objects: vec![object],
        }),
    )
}

pub fn looks_like_trust_list(data: &[u8]) -> bool {
    trusted_list::candidate(trim_ascii(data))
}

pub fn is_trust_list_file(data: &[u8], filename: Option<&str>) -> bool {
    looks_like_trust_list(data) || is_adobe_package(data, filename)
}

fn is_adobe_package(data: &[u8], filename: Option<&str>) -> bool {
    data.starts_with(b"%PDF-")
        && filename
            .and_then(|name| Path::new(name).extension())
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("acrobatsecuritysettings"))
}

pub fn recognizes_extension(extension: &str) -> bool {
    EXTENSIONS
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
}

/// Select a file by its contents, with a filename hint for ambiguous or damaged
/// ASN.1. Ordinary text and unsupported PEM block labels continue to other readers.
pub fn inspect(
    data: &[u8],
    filename: Option<&str>,
    serial: Option<&str>,
) -> Result<Option<Inspection>, String> {
    inspect_page(data, filename, serial, 1)
}

/// Inspect a one-based page of CRL entries while retaining the full match count.
pub fn inspect_page(
    data: &[u8],
    filename: Option<&str>,
    serial: Option<&str>,
    page: usize,
) -> Result<Option<Inspection>, String> {
    let start = page
        .checked_sub(1)
        .and_then(|index| index.checked_mul(MAX_ROWS))
        .ok_or("Enter a positive CRL page number")?;
    let extension = filename
        .and_then(|name| Path::new(name).extension())
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    let hinted = recognizes_extension(extension);
    let trimmed = trim_ascii(data);
    let xml = trusted_list::candidate(trimmed);
    let pgp_or_sshsig = openpgp_or_sshsig_candidate(trimmed, extension);
    let pem = !pgp_or_sshsig && pem_label(trimmed).is_some();
    let att = attestation::candidate(trimmed);
    let key_doc = keys::candidate(trimmed);
    if !(xml || pgp_or_sshsig || pem || att || key_doc || hinted || data.first() == Some(&0x30)) {
        return Ok(None);
    }
    if data.len() > MAX_INPUT_BYTES {
        return if hinted || xml || pgp_or_sshsig || pem || att || key_doc {
            Err("PKI inspection accepts files up to 32 MiB".into())
        } else {
            Ok(None)
        };
    }

    if is_adobe_package(data, filename) {
        return inspect_adobe_attachment(data, "", 0).map(Some);
    }

    let serial = serial.map(normalize_serial).transpose()?;
    let serial = serial.as_deref();
    let objects = if xml {
        let Some(object) = trusted_list::inspect(data, "", 0)? else {
            return Ok(None);
        };
        vec![object]
    } else if pgp_or_sshsig {
        let Some(objects) = inspect_openpgp_or_sshsig(data)? else {
            return Ok(None);
        };
        objects
    } else if att {
        let Some(objects) = attestation::inspect(trimmed)? else {
            return Ok(None);
        };
        objects
    } else if key_doc {
        let Some(objects) = keys::inspect(trimmed)? else {
            return Ok(None);
        };
        objects
    } else if pem {
        decode_pem(trimmed, serial, start)?
    } else if data.first() == Some(&0x30)
        || (hinted && matches!(extension.to_ascii_lowercase().as_str(), "asn1" | "der"))
    {
        let tree = asn1::parse(data);
        let mut object = if tree.issue.is_none()
            && tree
                .nodes
                .first()
                .is_some_and(|node| node.end == data.len())
        {
            objects::decode(data, extension, serial, start)
        } else {
            None
        };
        if object.is_none() && hinted {
            object = Some(Object::new(Kind::Asn1, "File bytes", data.len()));
        }
        let Some(mut object) = object else {
            return Ok(None);
        };
        object.asn1 = Some(tree);
        vec![object]
    } else {
        return Ok(None);
    };
    Ok(Some(Inspection {
        byte_size: data.len(),
        file_offsets: !xml && !pgp_or_sshsig && !pem && !att && !key_doc,
        warnings: Vec::new(),
        objects,
    }))
}

fn openpgp_or_sshsig_candidate(trimmed: &[u8], extension: &str) -> bool {
    if let Ok(head) = std::str::from_utf8(&trimmed[..trimmed.len().min(256)])
        && (head.contains("-----BEGIN PGP ") || head.contains("-----BEGIN SSH SIGNATURE-----"))
    {
        return true;
    }
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "asc" | "pgp" | "gpg" | "sig"
    ) && !trimmed.is_empty()
        && (trimmed[0] & 0x80) != 0
}

fn inspect_openpgp_or_sshsig(data: &[u8]) -> Result<Option<Vec<Object>>, String> {
    use crate::detached_sig;

    if std::str::from_utf8(data)
        .is_ok_and(|s| s.contains("-----BEGIN SSH SIGNATURE-----"))
    {
        let info = detached_sig::parse_sshsig(data)?;
        let mut obj = Object::new(Kind::SshSignature, "SSH Signature armor", data.len());
        obj.field("Version", info.version);
        obj.field("Namespace", info.namespace);
        obj.field("Key type", info.key_type);
        obj.field("Signature algorithm", info.signature_type);
        obj.field("Hash algorithm", info.hash_algorithm);
        obj.field("Key fingerprint", info.key_fingerprint_sha256);
        return Ok(Some(vec![obj]));
    }

    if std::str::from_utf8(data)
        .is_ok_and(|s| s.contains("-----BEGIN PGP SIGNED MESSAGE-----"))
    {
        let cs = detached_sig::parse_cleartext_signed_message(data)?;
        let sig = detached_sig::parse_openpgp_signature(&cs.signature_packets)?;
        let mut obj = Object::new(Kind::OpenPgpSignature, "OpenPGP Cleartext Signed Message", data.len());
        obj.field("Signature version", format!("v{}", sig.version));
        obj.field("Signature type", sig.sig_type_name);
        obj.field("Algorithm", sig.pub_algo);
        obj.field("Hash algorithm", sig.hash_algo);
        if let Some(fp) = sig.issuer_fingerprint {
            obj.field("Issuer fingerprint", fp);
        }
        if let Some(kid) = sig.issuer_key_id {
            obj.field("Issuer key ID", kid);
        }
        if let Some(ts) = sig.created_unix {
            obj.field("Created (Unix)", ts);
        }
        obj.field("Signed text bytes", cs.message_text.len());
        return Ok(Some(vec![obj]));
    }

    if let Ok(pk) = detached_sig::parse_openpgp_public_key(data) {
        let mut obj = Object::new(Kind::OpenPgpPublicKey, "OpenPGP Public Key", data.len());
        obj.field("Version", format!("v{}", pk.primary.version));
        obj.field("Algorithm", pk.primary.algorithm);
        obj.field("Fingerprint", pk.primary.fingerprint);
        obj.field("Key ID", pk.primary.key_id);
        obj.field("Created (Unix)", pk.primary.created_unix);
        if !pk.user_ids.is_empty() {
            obj.field("User IDs", pk.user_ids.join("; "));
        }
        if !pk.subkeys.is_empty() {
            let tbl = obj.table("Subkeys", &["Key ID", "Algorithm", "Fingerprint"], pk.subkeys.len());
            for sub in &pk.subkeys {
                tbl.rows.push(vec![
                    sub.key_id.clone(),
                    sub.algorithm.clone(),
                    sub.fingerprint.clone(),
                ]);
            }
        }
        return Ok(Some(vec![obj]));
    }

    if let Ok(sig) = detached_sig::parse_openpgp_signature(data) {
        let mut obj = Object::new(Kind::OpenPgpSignature, "OpenPGP Signature", data.len());
        obj.field("Signature version", format!("v{}", sig.version));
        obj.field("Signature type", sig.sig_type_name);
        obj.field("Algorithm", sig.pub_algo);
        obj.field("Hash algorithm", sig.hash_algo);
        if let Some(fp) = sig.issuer_fingerprint {
            obj.field("Issuer fingerprint", fp);
        }
        if let Some(kid) = sig.issuer_key_id {
            obj.field("Issuer key ID", kid);
        }
        if let Some(ts) = sig.created_unix {
            obj.field("Created (Unix)", ts);
        }
        return Ok(Some(vec![obj]));
    }

    if let Ok(msg) = detached_sig::inspect_openpgp_message(data) {
        let mut obj = Object::new(Kind::OpenPgpMessage, "OpenPGP Message", data.len());
        obj.field(
            "Password-protected (SKESK)",
            if msg.has_skesk_password { "Yes" } else { "No" },
        );
        if !msg.skesk_ciphers.is_empty() {
            obj.field("Symmetric cipher(s)", msg.skesk_ciphers.join(", "));
        }
        if !msg.pkesk_recipient_key_ids.is_empty() {
            obj.field(
                "Recipient key ID(s)",
                msg.pkesk_recipient_key_ids.join(", "),
            );
        }
        if let Some(v) = msg.seipd_version {
            obj.field("SEIPD version", format!("v{v}"));
        }
        if let Some(c) = msg.seipd_cipher {
            obj.field("AEAD cipher", c);
        }
        return Ok(Some(vec![obj]));
    }

    Ok(None)
}

/// Published sources. List contents are fetched only after the user selects a source.
#[derive(Debug, Deserialize)]
pub struct PublicSource {
    pub id: String,
    pub label: String,
    pub url: String,
    pub name: String,
    pub kind: Kind,
    pub limit: usize,
    pub web: bool,
}

pub fn public_sources() -> &'static [PublicSource] {
    static SOURCES: std::sync::OnceLock<Vec<PublicSource>> = std::sync::OnceLock::new();
    SOURCES.get_or_init(|| {
        serde_json::from_str(include_str!("../../../data/public-pki-sources.json"))
            .expect("public PKI source catalog is valid")
    })
}

/// Check the downloaded payload kind, then retain its public provenance.
pub fn inspect_public_source(
    source: &PublicSource,
    bytes: &[u8],
    fetched_at: i64,
) -> Result<Inspection, String> {
    use sha2::{Digest, Sha256};
    if bytes.len() > source.limit {
        return Err("Public PKI file exceeds the source size limit".into());
    }
    let mut report = if source.kind == Kind::AdobeTrustList && bytes.starts_with(b"%PDF-") {
        inspect_adobe_attachment(bytes, "", 0)?
    } else {
        inspect(bytes, Some(&source.name), None)?
            .ok_or("Could not identify the downloaded material")?
    };
    report.objects.retain(|object| object.kind == source.kind);
    if report.objects.is_empty() {
        return Err("Downloaded material does not match the registered source format".into());
    }
    let fetched_at = chrono::DateTime::from_timestamp(fetched_at, 0)
        .ok_or("Invalid retrieval date")?
        .to_rfc3339();
    for object in &mut report.objects {
        object.field("Official source", &source.url);
        object.field("Retrieved (UTC)", &fetched_at);
        object.field("SHA-256 (download)", hex(&Sha256::digest(bytes)));
    }
    Ok(report)
}

fn inspect_adobe_attachment(bytes: &[u8], query: &str, start: usize) -> Result<Inspection, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("Adobe trust-list packages must be 32 MiB or smaller".into());
    }
    let mut pdf =
        ibis_pdf::PdfContainer::from_bytes(bytes.to_vec()).map_err(|err| err.to_string())?;
    let attachments = ibis_pdf::signature_artifacts::read_trust_list_attachments(&mut pdf);
    let mut report = Inspection {
        byte_size: bytes.len(),
        file_offsets: false,
        warnings: Vec::new(),
        objects: Vec::new(),
    };
    for document in attachments.documents {
        if !looks_like_trust_list(&document.bytes) {
            continue;
        }
        match trusted_list::inspect(&document.bytes, query, start) {
            Ok(Some(mut object)) if object.kind == Kind::AdobeTrustList => {
                object.source = document.source;
                report.objects.push(object);
            }
            Err(error) => report
                .warnings
                .push(format!("{} · {error}", document.source)),
            _ => {}
        }
    }
    if attachments.incomplete {
        report
            .warnings
            .push("Some downloaded attachments could not be read".into());
    }
    if report.objects.is_empty() {
        return Err("Could not find an Adobe trust list in the PDF attachments".into());
    }
    Ok(report)
}

/// A PKI document retained in a parent file, named by its source location.
pub struct Artifact {
    pub source: String,
    pub name: &'static str,
    pub bytes: Vec<u8>,
    pub zero_padded: bool,
}

pub fn inspect_artifacts(artifacts: impl IntoIterator<Item = Artifact>) -> Inspection {
    let mut report = Inspection {
        byte_size: 0,
        file_offsets: false,
        warnings: Vec::new(),
        objects: Vec::new(),
    };
    for (index, artifact) in artifacts.into_iter().enumerate() {
        if index == 32 || report.byte_size.saturating_add(artifact.bytes.len()) > MAX_INPUT_BYTES {
            report
                .warnings
                .push("Additional signature evidence exceeds the preview limit".into());
            break;
        }
        report.byte_size += artifact.bytes.len();
        let bytes = if artifact.zero_padded {
            match unpad_der(&artifact.bytes) {
                Some(bytes) => bytes,
                None => {
                    report.warnings.push(format!(
                        "{} · invalid DER or nonzero padding",
                        artifact.source
                    ));
                    continue;
                }
            }
        } else {
            &artifact.bytes
        };
        match inspect(bytes, Some(artifact.name), None) {
            Ok(Some(parsed)) => {
                for mut object in parsed.objects {
                    object.source = artifact.source.clone();
                    report.objects.push(object);
                }
            }
            Ok(None) => report.warnings.push(format!(
                "{} · unsupported or empty evidence",
                artifact.source
            )),
            Err(error) => report
                .warnings
                .push(format!("{} · {error}", artifact.source)),
        }
    }
    report
}

fn unpad_der(data: &[u8]) -> Option<&[u8]> {
    use der::{Decode, Header, Reader, SliceReader, Tag};
    let mut reader = SliceReader::new(data).ok()?;
    let header = Header::decode(&mut reader).ok()?;
    if header.tag != Tag::Sequence {
        return None;
    }
    let end = usize::try_from(reader.position())
        .ok()?
        .checked_add(usize::try_from(header.length).ok()?)?;
    let (encoded, padding) = data.split_at_checked(end)?;
    padding.iter().all(|byte| *byte == 0).then_some(encoded)
}

fn normalize_serial(value: &str) -> Result<String, String> {
    let value = value.trim();
    let value = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value);
    let digits: String = value
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace() && *ch != ':')
        .collect();
    if digits.is_empty() || digits.len() > 128 || !digits.bytes().all(|ch| ch.is_ascii_hexdigit()) {
        return Err("Enter the CRL serial number in hexadecimal".into());
    }
    Ok(digits.trim_start_matches('0').to_ascii_uppercase())
}

fn trim_ascii(data: &[u8]) -> &[u8] {
    data.strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(data)
        .trim_ascii()
}

fn pem_label(data: &[u8]) -> Option<&str> {
    let line = data.split(|&b| b == b'\n').next()?.trim_ascii();
    let label =
        std::str::from_utf8(line.strip_prefix(b"-----BEGIN ")?.strip_suffix(b"-----")?).ok()?;
    matches!(
        label,
        "CERTIFICATE"
            | "X509 CRL"
            | "CERTIFICATE REQUEST"
            | "NEW CERTIFICATE REQUEST"
            | "PUBLIC KEY"
            | "CMS"
            | "PKCS7"
    )
    .then_some(label)
}

fn decode_pem(mut data: &[u8], serial: Option<&str>, start: usize) -> Result<Vec<Object>, String> {
    let mut objects = Vec::new();
    while !data.is_empty() {
        if objects.len() == MAX_PEM_BLOCKS {
            return Err("PEM block limit reached".into());
        }
        let label = pem_label(data).ok_or("Unexpected PEM block or additional data")?;
        let footer = format!("-----END {label}-----");
        let mut lines = data.split_inclusive(|&b| b == b'\n');
        lines.next();
        let mut payload = Vec::new();
        let mut found_end = false;
        for line in lines.by_ref() {
            let line = line.trim_ascii();
            if line == footer.as_bytes() {
                found_end = true;
                break;
            }
            if line.starts_with(b"-----") {
                return Err("PEM closing label does not match".into());
            }
            payload.extend_from_slice(line);
        }
        if !found_end {
            return Err("Missing PEM closing label".into());
        }
        let rest_len: usize = lines.map(<[u8]>::len).sum();
        data = data[data.len() - rest_len..].trim_ascii();
        let decoded = STANDARD.decode(payload).map_err(|_| "Invalid PEM base64")?;
        let tree = asn1::parse(&decoded);
        let mut object = if tree.issue.is_none()
            && tree
                .nodes
                .first()
                .is_some_and(|node| node.end == decoded.len())
        {
            objects::decode(&decoded, "", serial, start)
        } else {
            None
        }
        .unwrap_or_else(|| Object::new(Kind::Asn1, "", decoded.len()));
        let label_matches = matches!(
            (label, object.kind),
            ("CERTIFICATE", Kind::Certificate)
                | ("X509 CRL", Kind::Crl)
                | (
                    "CERTIFICATE REQUEST" | "NEW CERTIFICATE REQUEST",
                    Kind::CertificateRequest
                )
                | ("PUBLIC KEY", Kind::PublicKey)
                | ("CMS" | "PKCS7", Kind::Cms | Kind::TimestampToken)
        );
        if !label_matches {
            object
                .warnings
                .push("PEM label does not match a decoded object of that type".into());
        }
        object.source = format!(
            "{label} · PEM block {} · decoded byte offsets",
            objects.len() + 1
        );
        object.asn1 = Some(tree);
        objects.push(object);
    }
    Ok(objects)
}

pub fn preview(inspection: &Inspection, notice: String, tree_heading: String) -> Preview {
    let format = inspection
        .objects
        .first()
        .map_or(Kind::Asn1, |o| o.kind)
        .label();
    let mut blocks = vec![PreviewBlock::Callout {
        tone: CalloutTone::Info,
        title: format.into(),
        body: notice,
    }];
    for warning in &inspection.warnings {
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Warning,
            title: format.into(),
            body: warning.clone(),
        });
    }
    for object in &inspection.objects {
        append_preview(object, 0, &tree_heading, &mut blocks);
    }
    let field_count = blocks
        .iter()
        .filter(|b| matches!(b, PreviewBlock::KeyValue { .. }))
        .count();
    let table_count = blocks
        .iter()
        .filter(|b| matches!(b, PreviewBlock::Table { .. }))
        .count();
    Preview {
        format,
        fields: Vec::new(),
        credential: None,
        summary: PreviewSummary {
            byte_size: inspection.byte_size,
            field_count,
            table_count,
            ..PreviewSummary::default()
        },
        blocks,
    }
}

fn append_preview(
    object: &Object,
    depth: usize,
    tree_heading: &str,
    blocks: &mut Vec<PreviewBlock>,
) {
    blocks.push(PreviewBlock::Section {
        title: object.kind.label().into(),
        badge: Some(object.source.clone()),
        depth,
    });
    if !object.trust_paths.is_empty() {
        blocks.push(PreviewBlock::Section {
            title: "Declared relationships".into(),
            badge: Some(format!(
                "{} / {} paths",
                object.trust_paths.len().min(12),
                object.trust_paths.len()
            )),
            depth: depth + 1,
        });
        let mut previous: &[String] = &[];
        for path in object.trust_paths.iter().take(12) {
            let shared = previous
                .iter()
                .zip(&path.steps)
                .take_while(|(old, new)| old == new)
                .count();
            for (index, title) in path.steps.iter().enumerate().skip(shared) {
                blocks.push(PreviewBlock::Section {
                    title: title.clone(),
                    badge: None,
                    depth: depth + index + 2,
                });
            }
            for cert in &path.certificates {
                blocks.push(PreviewBlock::KeyValue {
                    depth: depth + path.steps.len() + 2,
                    key: cert.subject.clone(),
                    path: "SHA-256".into(),
                    value: cert.sha256.clone(),
                    kind: ValueKind::String,
                });
            }
            previous = &path.steps;
        }
    }
    for (key, value) in &object.fields {
        blocks.push(PreviewBlock::KeyValue {
            depth: depth + 1,
            key: key.clone(),
            path: String::new(),
            value: value.clone(),
            kind: ValueKind::String,
        });
    }
    for table in &object.tables {
        blocks.push(PreviewBlock::Table {
            title: Some(format!(
                "{} ({}/{})",
                table.title,
                table.rows.len(),
                table.total
            )),
            depth: depth + 1,
            headers: table.headers.iter().map(|s| (*s).to_string()).collect(),
            rows: table
                .rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|value| TableCellValue {
                            text: short(value),
                            kind: ValueKind::String,
                        })
                        .collect()
                })
                .collect(),
        });
    }
    for warning in &object.warnings {
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Warning,
            title: object.kind.label().into(),
            body: warning.clone(),
        });
    }
    if let Some(tree) = &object.asn1 {
        if let Some(issue) = &tree.issue {
            blocks.push(PreviewBlock::Callout {
                tone: CalloutTone::Warning,
                title: format!("ASN.1 @ 0x{:X}", issue.offset),
                body: issue.message.into(),
            });
        }
        blocks.push(PreviewBlock::Table {
            title: Some(format!(
                "{tree_heading} ({}/{})",
                tree.nodes.len(),
                tree.node_count
            )),
            depth: depth + 1,
            headers: ["Offset", "ASN.1 tag", "Length", "Value"]
                .map(str::to_string)
                .to_vec(),
            rows: tree
                .nodes
                .iter()
                .map(|node| {
                    [
                        format!("0x{:X}", node.offset),
                        format!(
                            "{}{} [{} {}]",
                            "· ".repeat(node.depth),
                            node.name,
                            node.class,
                            node.tag
                        ),
                        if node.indefinite_length {
                            format!("{} (BER)", node.value_length)
                        } else {
                            node.value_length.to_string()
                        },
                        node.value.clone().unwrap_or_default(),
                    ]
                    .into_iter()
                    .map(|text| TableCellValue {
                        text,
                        kind: ValueKind::String,
                    })
                    .collect()
                })
                .collect(),
        });
    }
    if object.trust_paths.is_empty() {
        for child in &object.embedded {
            append_preview(child, depth + 1, tree_heading, blocks);
        }
    }
}

fn short(value: &str) -> String {
    let mut chars = value.chars();
    let mut display: String = chars.by_ref().take(384).collect();
    if chars.next().is_some() {
        display.push('…');
    }
    display
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for byte in bytes.iter().take(64) {
        let _ = write!(out, "{byte:02X}");
    }
    if bytes.len() > 64 {
        out.push('…');
    }
    out
}

fn oid_label(oid: ObjectIdentifier) -> String {
    let value = oid.to_string();
    if value.starts_with(objects::mtc::MTC_DRAFT_OID_PREFIX) {
        return format!("id-alg-mtcProof (draft) ({value})");
    }
    crypto_profile::oid_label(oid)
}

/// A compact diagram of the current page. Repeated certificate fingerprints
/// share a node, while document declarations remain grouped by their source path.
pub fn trust_graph(object: &Object) -> Option<String> {
    use std::collections::{BTreeMap, BTreeSet};
    if object.trust_paths.is_empty() {
        return None;
    }
    let mut text = String::from("flowchart LR\n");
    let mut nodes = BTreeMap::new();
    let mut edges = BTreeSet::new();
    for path in object.trust_paths.iter().take(6) {
        let mut key = vec!["declaration".to_owned()];
        let mut last = None;
        for step in &path.steps {
            key.push(step.clone());
            let current = graph_node(&mut text, &mut nodes, key.clone(), step);
            if let Some(parent) = last {
                edges.insert((parent, current));
            }
            last = Some(current);
        }
        if let Some(parent) = last {
            for cert in path.certificates.iter().take(2) {
                let current = graph_node(
                    &mut text,
                    &mut nodes,
                    vec!["certificate".into(), cert.sha256.clone()],
                    &cert.subject,
                );
                edges.insert((parent, current));
            }
        }
    }
    if edges.is_empty() {
        return None;
    }
    for (from, to) in edges {
        let _ = writeln!(text, "  n{from} --> n{to}");
    }
    Some(text)
}

/// A compact Mermaid diagram of a CMS / CAdES long-term signature preservation timeline.
pub fn timeline_graph(object: &Object) -> Option<String> {
    objects::timeline::mermaid_graph(object)
}

/// A compact Mermaid diagram of an MTC certificate's Merkle subtree inclusion path.
pub fn mtc_merkle_graph(object: &Object) -> Option<String> {
    objects::mtc::merkle_mermaid_graph(object)
}

/// A compact Mermaid diagram of a Sigstore Bundle / in-toto Attestation provenance graph.
pub fn attestation_graph(object: &Object) -> Option<String> {
    attestation::mermaid_graph(object)
}

/// Select the primary Mermaid diagram for any inspected PKI object
/// (trust-list graph, MTC Merkle inclusion path, CAdES preservation timeline,
/// or Sigstore / in-toto provenance graph).
pub fn preview_graph(object: &Object) -> Option<String> {
    trust_graph(object)
        .or_else(|| mtc_merkle_graph(object))
        .or_else(|| timeline_graph(object))
        .or_else(|| attestation_graph(object))
}

fn graph_node(
    text: &mut String,
    nodes: &mut std::collections::BTreeMap<Vec<String>, usize>,
    key: Vec<String>,
    label: &str,
) -> usize {
    let next = nodes.len();
    match nodes.entry(key) {
        std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
        std::collections::btree_map::Entry::Vacant(entry) => {
            // A label stays on one line and cannot introduce Mermaid syntax.
            let label: String = label
                .chars()
                .take(34)
                .map(|ch| match ch {
                    '"' => '”',
                    '[' => '［',
                    ']' => '］',
                    '<' => '‹',
                    '>' => '›',
                    '&' => '＆',
                    '\\' | '`' | '#' | ';' => ' ',
                    ch if ch.is_control() => ' ',
                    ch => ch,
                })
                .collect();
            let _ = writeln!(text, "  n{next}[\"{label}\"]");
            *entry.insert(next)
        }
    }
}
