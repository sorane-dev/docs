// SPDX-License-Identifier: AGPL-3.0-only
//! Type-specific views. Parsing a claim does not establish its authenticity.

mod cades;
pub(super) mod mtc;
pub(super) mod timeline;
mod timestamp;

use cms::{
    cert::CertificateChoices,
    content_info::ContentInfo,
    revocation::RevocationInfoChoice,
    signed_data::{SignedData, SignerIdentifier},
};
use der::{
    Decode, Encode,
    asn1::{BitString, ObjectIdentifier, OctetString},
};
use sha2::{Digest, Sha256};
use x509_cert::{
    Certificate,
    crl::CertificateList,
    ext::{
        Extension, Extensions,
        pkix::{
            AuthorityInfoAccessSyntax, BaseCrlNumber, BasicConstraints, CertificatePolicies,
            CrlDistributionPoints, CrlNumber, CrlReason, ExtendedKeyUsage, KeyUsage,
            crl::dp::IssuingDistributionPoint,
            name::{DistributionPointName, GeneralName},
        },
    },
    request::CertReq,
    spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned},
};
use x509_ocsp::{BasicOcspResponse, CertId, CertStatus, OcspRequest, OcspResponse, ResponderId};

use super::{Kind, MAX_ROWS, Object, crypto_profile, hex, oid_label, short};

const SIGNED_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.2");
const BASIC_OCSP: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.48.1.1");
const OCSP_REVOCATION_INFO: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.16.2");
const NONCE: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.48.1.2");

pub(super) fn decode(
    data: &[u8],
    extension: &str,
    serial: Option<&str>,
    start: usize,
) -> Option<Object> {
    if let Ok(value) = Certificate::from_der(data) {
        return Some(certificate(&value, data, "File bytes"));
    }
    if let Ok(value) = CertificateList::from_der(data) {
        return Some(crl(value, data.len(), serial, start));
    }
    if let Ok(value) = OcspResponse::from_der(data) {
        return Some(ocsp_response(value, data.len()));
    }
    if let Ok(value) = OcspRequest::from_der(data)
        && !value.tbs_request.request_list.is_empty()
    {
        return Some(ocsp_request(value, data.len()));
    }
    if let Ok(value) = BasicOcspResponse::from_der(data) {
        let mut object = Object::new(Kind::OcspResponse, "BasicOCSPResponse", data.len());
        basic_ocsp(value, &mut object);
        return Some(object);
    }
    if let Ok(value) = ContentInfo::from_der(data)
        && value
            .content_type
            .to_string()
            .starts_with("1.2.840.113549.1.")
    {
        return Some(content_info(value, data.len(), "File bytes"));
    }
    if let Some(value) = timestamp::decode(data, extension) {
        return Some(value);
    }
    if let Ok(value) = CertReq::from_der(data) {
        let mut object = Object::new(Kind::CertificateRequest, "File bytes", data.len());
        object.field("Subject", value.info.subject);
        object.field(
            "Public key algorithm",
            algorithm(&value.info.public_key.algorithm),
        );
        object.field(
            "Public key size",
            crypto_profile::format_key_size(&value.info.public_key),
        );
        object.field("Signature algorithm", algorithm(&value.algorithm));
        object.field("Signature size (bytes)", value.signature.raw_bytes().len());
        let (posture, warnings) = crypto_profile::summarize_certificate_posture(
            &value.info.public_key,
            &value.algorithm,
            None,
            None,
        );
        object.field("Cryptographic profile", posture);
        object.warnings.extend(warnings);
        let table = object.table(
            "Request attributes",
            &["OID", "Values"],
            value.info.attributes.len(),
        );
        for attribute in value.info.attributes.iter().take(MAX_ROWS) {
            table.rows.push(vec![
                oid_label(attribute.oid),
                attribute.values.len().to_string(),
            ]);
        }
        return Some(object);
    }
    if let Ok(key) = SubjectPublicKeyInfoOwned::from_der(data) {
        let mut object = Object::new(Kind::PublicKey, "File bytes", data.len());
        object.field("Public key algorithm", algorithm(&key.algorithm));
        object.field("Encoded key size (bits)", key.subject_public_key.bit_len());
        object.field("Public key size", crypto_profile::format_key_size(&key));
        let (cat, level) = crypto_profile::classify_spki(&key);
        object.field(
            "Cryptographic profile",
            crypto_profile::format_profile(cat, level),
        );
        if let Some(bits) = crypto_profile::rsa_modulus_bits(&key)
            && bits < 2048
        {
            object.warnings.push(format!(
                "Weak legacy RSA key size observed: {bits} bits (< 2048)"
            ));
        }
        object.field("SHA-256 (SPKI)", hex(&Sha256::digest(data)));
        return Some(object);
    }
    None
}

fn algorithm(value: &AlgorithmIdentifierOwned) -> String {
    let name = oid_label(value.oid);
    match value
        .parameters
        .as_ref()
        .and_then(|parameters| parameters.decode_as::<ObjectIdentifier>().ok())
    {
        Some(oid) => format!("{name} · {}", oid_label(oid)),
        None => name,
    }
}

pub(super) fn certificate(value: &Certificate, data: &[u8], source: &str) -> Object {
    let tbs = &value.tbs_certificate;
    let mut object = Object::new(Kind::Certificate, source, data.len());
    object.field("Subject", &tbs.subject);
    object.field("Issuer", &tbs.issuer);
    object.field("Serial number (hex)", hex(tbs.serial_number.as_bytes()));
    object.field("Not before (UTC)", tbs.validity.not_before);
    object.field("Not after (UTC)", tbs.validity.not_after);
    object.field("Signature algorithm", algorithm(&value.signature_algorithm));
    object.field("Signature size (bytes)", value.signature.raw_bytes().len());
    object.field(
        "Public key algorithm",
        algorithm(&tbs.subject_public_key_info.algorithm),
    );
    object.field(
        "Public key size",
        crypto_profile::format_key_size(&tbs.subject_public_key_info),
    );

    let alt_spki = find_extension(tbs.extensions.as_ref(), crypto_profile::OID_ALT_SPKI)
        .and_then(|ext| SubjectPublicKeyInfoOwned::from_der(ext.extn_value.as_bytes()).ok());
    let alt_sig_alg = find_extension(tbs.extensions.as_ref(), crypto_profile::OID_ALT_SIG_ALG)
        .and_then(|ext| AlgorithmIdentifierOwned::from_der(ext.extn_value.as_bytes()).ok());
    let alt_sig_bytes = find_extension(tbs.extensions.as_ref(), crypto_profile::OID_ALT_SIG_VAL)
        .and_then(|ext| BitString::from_der(ext.extn_value.as_bytes()).ok())
        .map(|bits| bits.raw_bytes().len());

    let (posture, warnings) = crypto_profile::summarize_certificate_posture(
        &tbs.subject_public_key_info,
        &value.signature_algorithm,
        alt_spki.as_ref(),
        alt_sig_alg.as_ref(),
    );
    object.field("Cryptographic profile", posture);
    object.warnings.extend(warnings);
    object.field("SHA-256", hex(&Sha256::digest(data)));

    if alt_spki.is_some() || alt_sig_alg.is_some() || alt_sig_bytes.is_some() {
        let (primary_cat, primary_level) =
            crypto_profile::classify_spki(&tbs.subject_public_key_info);
        let alt_posture = alt_spki
            .as_ref()
            .map(crypto_profile::classify_spki)
            .or_else(|| alt_sig_alg.as_ref().map(crypto_profile::classify_algorithm))
            .map(|(cat, level)| crypto_profile::format_profile(cat, level))
            .unwrap_or_default();
        let table = object.table(
            "Dual-key / Catalyst profile",
            &[
                "Role",
                "Public key algorithm",
                "Key size",
                "Signature algorithm",
                "Signature bytes",
                "Posture",
            ],
            2,
        );
        table.rows.push(vec![
            "Primary".into(),
            algorithm(&tbs.subject_public_key_info.algorithm),
            crypto_profile::format_key_size(&tbs.subject_public_key_info),
            algorithm(&value.signature_algorithm),
            value.signature.raw_bytes().len().to_string(),
            crypto_profile::format_profile(primary_cat, primary_level),
        ]);
        table.rows.push(vec![
            "Alternative (Catalyst)".into(),
            alt_spki
                .as_ref()
                .map(|spki| algorithm(&spki.algorithm))
                .unwrap_or_else(|| "Not present".into()),
            alt_spki
                .as_ref()
                .map(crypto_profile::format_key_size)
                .unwrap_or_default(),
            alt_sig_alg
                .as_ref()
                .map(algorithm)
                .unwrap_or_else(|| "Not present".into()),
            alt_sig_bytes.map(|len| len.to_string()).unwrap_or_default(),
            alt_posture,
        ]);
    }

    append_sct_table(
        &mut object,
        tbs.extensions.as_ref(),
        crypto_profile::OID_CT_PRECERT_SCTS,
    );
    append_trust_profile_details(&mut object, data, tbs.extensions.as_ref());
    mtc::append_mtc_details(&mut object, value);
    extensions(
        &mut object,
        tbs.extensions.as_ref(),
        "Certificate extensions",
    );
    object
}

fn append_trust_profile_details(
    object: &mut Object,
    der: &[u8],
    exts: Option<&Extensions>,
) {
    if let Some(qc) = sorane_trust::parse_qc_statements_from_der(der) {
        let mut flags = Vec::new();
        if qc.qc_compliance {
            flags.push("QcCompliance".to_owned());
        }
        if qc.qc_sscd {
            flags.push("QcQSCD/QcSSCD".to_owned());
        }
        for qtype in &qc.qc_types {
            flags.push(format!("{qtype:?}"));
        }
        if !flags.is_empty() {
            object.field("eIDAS QCStatements", flags.join(", "));
        }
        if let Some(years) = qc.qc_retention_period {
            object.field("QC retention period (years)", years);
        }
        if let Some(limit) = &qc.qc_limit_value {
            object.field(
                "QC limit value",
                format!("{} {}×10^{}", limit.currency, limit.amount, limit.exponent),
            );
        }
        if !qc.qc_pds_locations.is_empty() {
            let pds = qc
                .qc_pds_locations
                .iter()
                .map(|p| format!("{} ({})", p.url, p.language))
                .collect::<Vec<_>>()
                .join(", ");
            object.field("QC PDS locations", pds);
        }
    }

    let sem_ids = sorane_trust::extract_subject_semantic_identifiers_from_der(der);
    if !sem_ids.is_empty() {
        let summary = sem_ids
            .iter()
            .map(|id| format!("{}: {}", id.attribute, id.raw))
            .collect::<Vec<_>>()
            .join(", ");
        object.field("ETSI semantic identifier", summary);
    }

    if let Some(aia) = sorane_trust::parse_authority_access_from_der(der) {
        if !aia.ocsp_urls.is_empty() {
            object.field("AIA OCSP URLs", aia.ocsp_urls.join(", "));
        }
        if !aia.ca_issuers_urls.is_empty() {
            object.field("AIA CA Issuers URLs", aia.ca_issuers_urls.join(", "));
        }
        if !aia.crl_distribution_points.is_empty() {
            object.field("CDP CRL URLs", aia.crl_distribution_points.join(", "));
        }
    }

    // Conditionally evaluate C2PA certificate profile only when C2PA EKU/policy OID is present.
    let has_c2pa_marker = exts.into_iter().flatten().any(|ext| {
        let oid = ext.extn_id.to_string();
        if oid == sorane_trust::C2PA_OID_ASSURANCE_LEVEL_EXT {
            return true;
        }
        if oid == "2.5.29.37"
            && let Ok(eku) = ExtendedKeyUsage::from_der(ext.extn_value.as_bytes())
        {
            return eku
                .0
                .iter()
                .any(|k| k.to_string() == sorane_trust::C2PA_OID_EKU_CLAIM_SIGNING);
        }
        if oid == "2.5.29.32"
            && let Ok(policies) = CertificatePolicies::from_der(ext.extn_value.as_bytes())
        {
            return policies
                .0
                .iter()
                .any(|p| p.policy_identifier.to_string() == sorane_trust::C2PA_OID_CERT_POLICY);
        }
        false
    });
    if has_c2pa_marker
        && let Ok(report) =
            sorane_trust::inspect_c2pa_cert_profile(der, sorane_trust::C2paCertRole::ClaimSigner)
    {
        object.field(
            "C2PA certificate profile",
            if report.compliant {
                "Compliant (ClaimSigner)"
            } else {
                "Non-compliant (ClaimSigner)"
            },
        );
        for f in report.findings {
            object.warnings.push(format!("C2PA profile: {f}"));
        }
    }

    // Conditionally evaluate EUDI Wallet profile when eIDAS/ETSI TS 119 412-6 markers appear.
    let has_eudi_marker = exts.into_iter().flatten().any(|ext| {
        ext.extn_id.to_string() == "2.5.29.32"
            && CertificatePolicies::from_der(ext.extn_value.as_bytes()).is_ok_and(|policies| {
                policies
                    .0
                    .iter()
                    .any(|p| p.policy_identifier.to_string().starts_with("0.4.0.194126."))
            })
    });
    if has_eudi_marker
        && let Ok(report) = sorane_trust::inspect_eudi_wallet_cert_profile(
            der,
            sorane_trust::EudiCertRole::QeaaProvider,
        )
    {
        object.field(
            "EUDI Wallet profile (TS 119 412-6)",
            if report.compliant {
                "Compliant"
            } else {
                "Findings present"
            },
        );
        for f in report.findings {
            object.warnings.push(format!("EUDI profile: {f}"));
        }
    }
}

fn find_extension<'a>(values: Option<&'a Extensions>, oid: &str) -> Option<&'a Extension> {
    values
        .into_iter()
        .flatten()
        .find(|ext| ext.extn_id.to_string() == oid)
}

fn append_sct_table(object: &mut Object, values: Option<&Extensions>, oid: &str) {
    let Some(ext) = find_extension(values, oid) else {
        return;
    };
    match crypto_profile::decode_sct_extension(ext.extn_value.as_bytes()) {
        Ok(entries) if !entries.is_empty() => {
            let table = object.table(
                "Signed Certificate Timestamps (CT)",
                &[
                    "Version",
                    "Log ID (hex)",
                    "Timestamp (UTC)",
                    "Signature algorithm",
                    "Signature bytes",
                ],
                entries.len(),
            );
            for entry in entries.iter().take(MAX_ROWS) {
                table.rows.push(vec![
                    format!("v{}", entry.version + 1),
                    entry.log_id_hex.clone(),
                    entry.timestamp_utc.clone(),
                    entry.signature_algorithm.clone(),
                    entry.signature_bytes.to_string(),
                ]);
            }
        }
        Ok(_) => {}
        Err(reason) => {
            object
                .warnings
                .push(format!("Could not decode CT SCT extension: {reason}"));
        }
    }
}

fn crl(value: CertificateList, size: usize, serial: Option<&str>, start: usize) -> Object {
    let tbs = value.tbs_cert_list;
    let mut object = Object::new(Kind::Crl, "File bytes", size);
    object.field("Issuer", tbs.issuer);
    object.field("This update (UTC)", tbs.this_update);
    if let Some(next) = tbs.next_update {
        object.field("Next update (UTC)", next);
    }
    object.field("Signature algorithm", algorithm(&value.signature_algorithm));
    extensions(&mut object, tbs.crl_extensions.as_ref(), "CRL extensions");
    let entries = tbs.revoked_certificates.as_deref().unwrap_or_default();
    object.field("Revocation entries", entries.len());
    let table = object.table(
        "Revocation entries",
        &[
            "Serial (hex)",
            "Revocation date (UTC)",
            "Reason",
            "Invalidity date",
            "Certificate issuer",
        ],
        0,
    );
    let mut matched = entries.iter().filter(|entry| {
        serial.is_none_or(|serial| {
            hex(entry.serial_number.as_bytes()).trim_start_matches('0') == serial
        })
    });
    table.start = matched.by_ref().take(start).count();
    for entry in matched.by_ref().take(MAX_ROWS) {
        let number = hex(entry.serial_number.as_bytes());
        let details = |oid: &str| {
            entry
                .crl_entry_extensions
                .iter()
                .flatten()
                .find(|e| e.extn_id.to_string() == oid)
                .map(extension_value)
                .unwrap_or_default()
        };
        table.rows.push(vec![
            number,
            entry.revocation_date.to_string(),
            details("2.5.29.21"),
            details("2.5.29.24"),
            details("2.5.29.29"),
        ]);
    }
    table.total = table.start + table.rows.len() + matched.count();
    object
}

fn cert_id(id: &CertId) -> Vec<String> {
    vec![
        hex(id.serial_number.as_bytes()),
        algorithm(&id.hash_algorithm),
        hex(id.issuer_name_hash.as_bytes()),
        hex(id.issuer_key_hash.as_bytes()),
    ]
}

fn ocsp_request(value: OcspRequest, size: usize) -> Object {
    let data = value.tbs_request;
    let mut object = Object::new(Kind::OcspRequest, "File bytes", size);
    if let Some(name) = data.requestor_name.as_ref() {
        object.field("Requestor", general_name(name));
    }
    if let Some(signature) = value.optional_signature {
        object.field(
            "Signature algorithm",
            algorithm(&signature.signature_algorithm),
        );
        certificates(&mut object, signature.certs.as_deref().unwrap_or_default());
    }
    extensions(
        &mut object,
        data.request_extensions.as_ref(),
        "Request extensions",
    );
    let table = object.table(
        "Requested certificates",
        &[
            "Serial (hex)",
            "Hash algorithm",
            "Issuer name hash",
            "Issuer key hash",
        ],
        data.request_list.len(),
    );
    table.rows.extend(
        data.request_list
            .iter()
            .take(MAX_ROWS)
            .map(|entry| cert_id(&entry.req_cert)),
    );
    for (index, entry) in data.request_list.iter().take(MAX_ROWS).enumerate() {
        if entry.single_request_extensions.is_some() {
            object.field("Request entry extensions", index + 1);
            extensions(
                &mut object,
                entry.single_request_extensions.as_ref(),
                "Request entry extensions",
            );
        }
    }
    object
}

fn ocsp_response(value: OcspResponse, size: usize) -> Object {
    let mut object = Object::new(Kind::OcspResponse, "File bytes", size);
    object.field("Response status", format!("{:?}", value.response_status));
    if let Some(body) = value.response_bytes {
        object.field("Response type", oid_label(body.response_type));
        if body.response_type == BASIC_OCSP {
            let bytes = body.response.as_bytes();
            let tree = super::asn1::parse(bytes);
            let mut embedded = Object::new(
                Kind::OcspResponse,
                "BasicOCSPResponse · offsets within response OCTET STRING",
                bytes.len(),
            );
            if tree.issue.is_none() {
                match BasicOcspResponse::from_der(bytes) {
                    Ok(value) => basic_ocsp(value, &mut embedded),
                    Err(_) => embedded
                        .warnings
                        .push("Could not decode BasicOCSPResponse".into()),
                }
            }
            embedded.asn1 = Some(tree);
            object.embedded.push(embedded);
        }
    }
    object
}

fn basic_ocsp(value: BasicOcspResponse, object: &mut Object) {
    let data = value.tbs_response_data;
    let responder = match data.responder_id {
        ResponderId::ByName(name) => name.to_string(),
        ResponderId::ByKey(hash) => hex(hash.as_bytes()),
    };
    object.field("Responder ID", responder);
    object.field("Produced at (UTC)", data.produced_at.0.to_date_time());
    object.field("Signature algorithm", algorithm(&value.signature_algorithm));
    extensions(
        object,
        data.response_extensions.as_ref(),
        "Response extensions",
    );
    append_sct_table(
        object,
        data.response_extensions.as_ref(),
        crypto_profile::OID_CT_OCSP_SCTS,
    );
    certificates(object, value.certs.as_deref().unwrap_or_default());
    let table = object.table(
        "Certificate status claims",
        &[
            "Serial (hex)",
            "Hash algorithm",
            "Issuer name hash",
            "Issuer key hash",
            "Claim",
            "This update (UTC)",
            "Next update (UTC)",
        ],
        data.responses.len(),
    );
    for entry in data.responses.iter().take(MAX_ROWS) {
        let status = match entry.cert_status {
            CertStatus::Good(_) => "good".into(),
            CertStatus::Unknown(_) => "unknown".into(),
            CertStatus::Revoked(info) => format!(
                "revoked · {} · {}",
                info.revocation_time.0.to_date_time(),
                info.revocation_reason
                    .map(|reason| format!("{reason:?}"))
                    .unwrap_or_default()
            ),
        };
        let mut row = cert_id(&entry.cert_id);
        row.extend([
            status,
            entry.this_update.0.to_date_time().to_string(),
            entry
                .next_update
                .map(|next| next.0.to_date_time().to_string())
                .unwrap_or_default(),
        ]);
        table.rows.push(row);
    }
    for (index, entry) in data.responses.iter().take(MAX_ROWS).enumerate() {
        if entry.single_extensions.is_some() {
            object.field("Response entry extensions", index + 1);
            append_sct_table(
                object,
                entry.single_extensions.as_ref(),
                crypto_profile::OID_CT_OCSP_SCTS,
            );
            extensions(
                object,
                entry.single_extensions.as_ref(),
                "Response entry extensions",
            );
        }
    }
}

fn extensions(object: &mut Object, values: Option<&Extensions>, title: &'static str) {
    let Some(values) = values else { return };
    let table = object.table(title, &["OID", "Critical", "Value"], values.len());
    for value in values.iter().take(MAX_ROWS) {
        let duplicates = values
            .iter()
            .filter(|ext| ext.extn_id == value.extn_id)
            .take(2)
            .count()
            > 1;
        let mut label = oid_label(value.extn_id);
        if duplicates {
            label.push_str(" · duplicate");
        }
        table.rows.push(vec![
            label,
            value.critical.to_string(),
            short(&extension_value(value)),
        ]);
    }
}

fn extension_value(ext: &Extension) -> String {
    let data = ext.extn_value.as_bytes();
    let oid = ext.extn_id.to_string();
    let decoded = match oid.as_str() {
        "2.5.29.14" => OctetString::from_der(data)
            .ok()
            .map(|ski| hex(ski.as_bytes())),
        "2.5.29.15" => KeyUsage::from_der(data)
            .ok()
            .map(|value| format!("{:?}", value.0)),
        "2.5.29.19" => BasicConstraints::from_der(data)
            .ok()
            .map(|c| format!("CA={} · path length {:?}", c.ca, c.path_len_constraint)),
        "2.5.29.20" => CrlNumber::from_der(data).ok().map(|n| hex(n.0.as_bytes())),
        "2.5.29.27" => BaseCrlNumber::from_der(data)
            .ok()
            .map(|n| hex(n.0.as_bytes())),
        "2.5.29.21" => CrlReason::from_der(data)
            .ok()
            .map(|value| format!("{value:?}")),
        "2.5.29.24" => der::asn1::GeneralizedTime::from_der(data)
            .ok()
            .map(|value| value.to_date_time().to_string()),
        "2.5.29.17" | "2.5.29.29" => Vec::<GeneralName>::from_der(data).ok().map(|names| {
            names
                .iter()
                .take(MAX_ROWS)
                .map(general_name)
                .collect::<Vec<_>>()
                .join(" · ")
        }),
        "2.5.29.37" => ExtendedKeyUsage::from_der(data).ok().map(|value| {
            value
                .0
                .iter()
                .take(MAX_ROWS)
                .map(|oid| oid_label(*oid))
                .collect::<Vec<_>>()
                .join(" · ")
        }),
        "2.5.29.32" => CertificatePolicies::from_der(data).ok().map(|value| {
            value
                .0
                .iter()
                .take(MAX_ROWS)
                .map(|policy| oid_label(policy.policy_identifier))
                .collect::<Vec<_>>()
                .join(" · ")
        }),
        "2.5.29.28" => IssuingDistributionPoint::from_der(data).ok().map(|value| {
            format!(
                "indirect={} · user={} · CA={} · attribute={} · reasons={:?} · {}",
                value.indirect_crl,
                value.only_contains_user_certs,
                value.only_contains_ca_certs,
                value.only_contains_attribute_certs,
                value.only_some_reasons,
                distribution_point(value.distribution_point.as_ref())
            )
        }),
        "2.5.29.31" => CrlDistributionPoints::from_der(data).ok().map(|value| {
            value
                .0
                .iter()
                .take(MAX_ROWS)
                .map(|point| distribution_point(point.distribution_point.as_ref()))
                .collect::<Vec<_>>()
                .join(" · ")
        }),
        "1.3.6.1.5.5.7.1.1" => AuthorityInfoAccessSyntax::from_der(data).ok().map(|value| {
            value
                .0
                .iter()
                .take(MAX_ROWS)
                .map(|entry| {
                    format!(
                        "{} · {}",
                        oid_label(entry.access_method),
                        general_name(&entry.access_location)
                    )
                })
                .collect::<Vec<_>>()
                .join(" · ")
        }),
        crypto_profile::OID_ALT_SPKI => {
            SubjectPublicKeyInfoOwned::from_der(data).ok().map(|spki| {
                let (cat, level) = crypto_profile::classify_spki(&spki);
                format!(
                    "{} · {} · {}",
                    algorithm(&spki.algorithm),
                    crypto_profile::format_key_size(&spki),
                    crypto_profile::format_profile(cat, level),
                )
            })
        }
        crypto_profile::OID_ALT_SIG_ALG => {
            AlgorithmIdentifierOwned::from_der(data).ok().map(|alg| {
                let (cat, level) = crypto_profile::classify_algorithm(&alg);
                format!(
                    "{} · {}",
                    algorithm(&alg),
                    crypto_profile::format_profile(cat, level),
                )
            })
        }
        crypto_profile::OID_ALT_SIG_VAL => BitString::from_der(data)
            .ok()
            .map(|bits| format!("{} bytes", bits.raw_bytes().len())),
        crypto_profile::OID_CT_PRECERT_SCTS | crypto_profile::OID_CT_OCSP_SCTS => {
            crypto_profile::decode_sct_extension(data)
                .ok()
                .map(|entries| {
                    let count = entries.len();
                    let label = if count == 1 { "SCT" } else { "SCTs" };
                    let first_ts = entries
                        .first()
                        .map(|e| e.timestamp_utc.as_str())
                        .unwrap_or_default();
                    if first_ts.is_empty() {
                        format!("{count} {label}")
                    } else {
                        format!("{count} {label} · first {first_ts}")
                    }
                })
        }
        "1.3.6.1.4.1.11129.2.4.3" => {
            if data == [0x05, 0x00] {
                Some("DER NULL (precertificate poison)".into())
            } else {
                None
            }
        }
        _ if ext.extn_id == NONCE => OctetString::from_der(data).ok().map(|nonce| {
            let bytes = nonce.as_bytes();
            let range = if (1..=128).contains(&bytes.len()) {
                ""
            } else {
                " · outside RFC 9654 range"
            };
            format!("{} bytes{range} · {}", bytes.len(), hex(bytes))
        }),
        _ => return hex(data),
    };
    decoded.unwrap_or_else(|| format!("Could not decode · {}", hex(data)))
}

fn distribution_point(value: Option<&DistributionPointName>) -> String {
    match value {
        Some(DistributionPointName::FullName(names)) => names
            .iter()
            .take(MAX_ROWS)
            .map(general_name)
            .collect::<Vec<_>>()
            .join(" · "),
        Some(DistributionPointName::NameRelativeToCRLIssuer(name)) => name.to_string(),
        None => String::new(),
    }
}

fn general_name(value: &GeneralName) -> String {
    match value {
        GeneralName::Rfc822Name(name)
        | GeneralName::DnsName(name)
        | GeneralName::UniformResourceIdentifier(name) => name.to_string(),
        GeneralName::DirectoryName(name) => short(&name.to_string()),
        GeneralName::IpAddress(address) => hex(address.as_bytes()),
        GeneralName::RegisteredId(oid) => oid_label(*oid),
        _ => "Other name form".into(),
    }
}

fn certificates(object: &mut Object, certs: &[Certificate]) {
    object.field("Embedded certificates", certs.len());
    for cert in certs.iter().take(8) {
        if let Ok(der) = cert.to_der() {
            object
                .embedded
                .push(certificate(cert, &der, "Embedded certificate"));
        }
    }
}

fn content_info(value: ContentInfo, size: usize, source: &str) -> Object {
    content_info_at_depth(value, size, source, 0)
}

fn content_info_at_depth(value: ContentInfo, size: usize, source: &str, depth: usize) -> Object {
    let mut object = Object::new(Kind::Cms, source, size);
    object.field("Content type", oid_label(value.content_type));
    if value.content_type != SIGNED_DATA {
        return object;
    }
    let Ok(signed) = value.content.decode_as::<SignedData>() else {
        object
            .warnings
            .push("Could not decode CMS SignedData".into());
        return object;
    };
    let content = &signed.encap_content_info;
    object.field(
        "Encapsulated content type",
        oid_label(content.econtent_type),
    );
    object.field(
        "Content",
        if content.econtent.is_some() {
            "Embedded"
        } else {
            "Detached / absent"
        },
    );
    if let Some(value) = content.econtent.as_ref()
        && let Ok(bytes) = value.decode_as::<OctetString>()
    {
        object.field("Content size (bytes)", bytes.as_bytes().len());
        if content.econtent_type == timestamp::TST_INFO {
            object.kind = Kind::TimestampToken;
            if let Some(info) = timestamp::token_info(bytes.as_bytes()) {
                object.embedded.push(info);
            } else {
                object
                    .warnings
                    .push("Could not decode RFC 3161 TSTInfo".into());
            }
        }
    }
    let table = object.table(
        "Signer information",
        &[
            "Signer identifier",
            "Digest",
            "Signature",
            "Signed attribute OIDs",
            "Unsigned attribute OIDs",
        ],
        signed.signer_infos.0.len(),
    );
    for signer in signed.signer_infos.0.iter().take(MAX_ROWS) {
        let id = match &signer.sid {
            SignerIdentifier::IssuerAndSerialNumber(value) => {
                format!("{} · {}", value.issuer, hex(value.serial_number.as_bytes()))
            }
            SignerIdentifier::SubjectKeyIdentifier(value) => hex(value.0.as_bytes()),
        };
        let attr_oids = |attrs: Option<&x509_cert::attr::Attributes>| {
            attrs
                .into_iter()
                .flat_map(|attrs| attrs.iter())
                .take(MAX_ROWS)
                .map(|attr| oid_label(attr.oid))
                .collect::<Vec<_>>()
                .join(" · ")
        };
        table.rows.push(vec![
            id,
            algorithm(&signer.digest_alg),
            algorithm(&signer.signature_algorithm),
            attr_oids(signer.signed_attrs.as_ref()),
            attr_oids(signer.unsigned_attrs.as_ref()),
        ]);
    }
    for (index, signer) in signed.signer_infos.0.iter().take(8).enumerate() {
        let signed_attrs = signer.signed_attrs.iter().flat_map(|attrs| attrs.iter());
        let unsigned_attrs = signer.unsigned_attrs.iter().flat_map(|attrs| attrs.iter());
        for attr in signed_attrs.chain(unsigned_attrs).take(MAX_ROWS) {
            for value in attr.values.iter().take(2) {
                let description = match attr.oid.to_string().as_str() {
                    "1.2.840.113549.1.9.3" => {
                        value.decode_as::<ObjectIdentifier>().ok().map(oid_label)
                    }
                    "1.2.840.113549.1.9.4" => value
                        .decode_as::<OctetString>()
                        .ok()
                        .map(|bytes| hex(bytes.as_bytes())),
                    "1.2.840.113549.1.9.5" => value
                        .to_der()
                        .ok()
                        .and_then(|encoded| x509_cert::time::Time::from_der(&encoded).ok())
                        .map(|time| time.to_string()),
                    _ => None,
                };
                if let Some(description) = description {
                    object.field(
                        format!("Signer {} · {}", index + 1, oid_label(attr.oid)),
                        description,
                    );
                }
            }
        }
        if let Some(attrs) = &signer.unsigned_attrs {
            cades::append_evidence(&mut object, attrs, depth);
        }
    }
    if let Some(certs) = &signed.certificates {
        object.field("Embedded certificate choices", certs.0.len());
        for choice in certs.0.iter().take(8) {
            if let CertificateChoices::Certificate(cert) = choice
                && let Ok(der) = cert.to_der()
            {
                object
                    .embedded
                    .push(certificate(cert, &der, "CMS certificate"));
            }
        }
    }
    if let Some(crls) = &signed.crls {
        object.field("Embedded revocation information choices", crls.0.len());
        for item in crls.0.iter().take(8) {
            match item {
                RevocationInfoChoice::Crl(value) => {
                    if let Ok(der) = value.to_der() {
                        let mut evidence = crl(value.clone(), der.len(), None, 0);
                        evidence.source = "CMS CRL · decoded DER offsets".into();
                        evidence.asn1 = Some(super::asn1::parse(&der));
                        object.embedded.push(evidence);
                    }
                }
                RevocationInfoChoice::Other(value)
                    if value.other_format.oid == OCSP_REVOCATION_INFO =>
                {
                    if let Ok(response) = value.other.decode_as::<OcspResponse>() {
                        let mut evidence = ocsp_response(response, value.other.value().len());
                        evidence.source = "CMS revocation information · OCSP".into();
                        object.embedded.push(evidence);
                    }
                }
                RevocationInfoChoice::Other(value) => object.field(
                    "Other revocation information",
                    oid_label(value.other_format.oid),
                ),
            }
        }
    }
    if depth == 0 {
        timeline::append_timeline(&mut object);
    }
    object
}
