// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Offline X.509 certificate, CRL, policy, location-hint, and candidate-path observations.
//! All outputs are unauthenticated structural observations and do not establish trust, validity, or revocation.

use sha2::{Digest, Sha256};

use crate::{Error, Package};
use crate::xml::{Document, NodeId};

use super::{
    NS_DSIG, decode_strict_base64,
    x509::{
        inspect_ecdsa_x509_signature, inspect_rsa_pss_x509_signature, rsa_x509_hash, verify_rsa_sha2,
    },
};

/// Unauthenticated metadata from one certificate's `certificatePolicies`.
/// No policy tree, qualifiers, path, jurisdiction, or legal status is validated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CertificatePolicyObservations {
    Absent,
    InvalidOrDuplicateExtension,
    Present {
        critical: bool,
        total: usize,
        inspected: usize,
        truncated: bool,
        repeated_oid_entries_inspected: usize,
        any_policy_inspected: bool,
        qualifier_entries_inspected: usize,
        empty_qualifier_sequences_inspected: usize,
        examples: Vec<String>,
    },
}

/// Inspect policy extension metadata in an explicitly supplied certificate.
pub fn inspect_certificate_policies(certificate_der: &[u8]) -> Result<CertificatePolicyObservations, Error> {
    use x509_cert::{Certificate, der::Decode, ext::pkix::CertificatePolicies};
    if certificate_der.len() > 1024 * 1024 {
        return Err(Error::new("Certificate is too large"));
    }
    let cert = Certificate::from_der(certificate_der).map_err(|_| Error::new("Invalid certificate"))?;
    let (critical, policies) = match cert.tbs_certificate.get::<CertificatePolicies>() {
        Ok(None) => return Ok(CertificatePolicyObservations::Absent),
        Ok(Some((critical, policies))) if !policies.0.is_empty() => (critical, policies),
        _ => return Ok(CertificatePolicyObservations::InvalidOrDuplicateExtension),
    };
    let total = policies.0.len();
    let mut seen = Vec::with_capacity(64);
    let mut examples = Vec::new();
    let mut repeated = 0usize;
    let mut any_policy = false;
    let mut qualifier_entries = 0usize;
    let mut empty_qualifiers = 0usize;
    for policy in policies.0.iter().take(64) {
        if seen.contains(&policy.policy_identifier) {
            repeated += 1;
        } else {
            seen.push(policy.policy_identifier);
        }
        let oid = policy.policy_identifier.to_string();
        any_policy |= oid == "2.5.29.32.0";
        if examples.len() < 8 {
            examples.push(oid);
        }
        if let Some(qualifiers) = &policy.policy_qualifiers {
            qualifier_entries += 1;
            if qualifiers.is_empty() {
                empty_qualifiers += 1;
            }
        }
    }
    Ok(CertificatePolicyObservations::Present {
        critical,
        total,
        inspected: total.min(64),
        truncated: total > 64,
        repeated_oid_entries_inspected: repeated,
        any_policy_inspected: any_policy,
        qualifier_entries_inspected: qualifier_entries,
        empty_qualifier_sequences_inspected: empty_qualifiers,
        examples,
    })
}

/// Encoded policy-related data from one untrusted certificate. No values are
/// applied as path constraints or treated as evidence of policy compliance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificatePolicyControls {
    pub mappings: CertificateControl<CertificatePolicyMappings>,
    pub constraints: CertificateControl<CertificatePolicyConstraints>,
    pub inhibit_any_policy: CertificateControl<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CertificateControl<T> {
    Absent,
    /// Includes invalid, duplicate, and values outside this parser's limits.
    UnparsedOrDuplicate,
    Present { critical: bool, value: T },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificatePolicyMappings {
    pub total: usize,
    pub inspected: usize,
    pub truncated: bool,
    pub any_policy_pairs_inspected: usize,
    pub repeated_pairs_inspected: usize,
    /// At most eight literal issuer/subject OID pairs; no mapping is applied.
    pub examples: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificatePolicyConstraints {
    pub require_explicit_policy: Option<u32>,
    pub inhibit_policy_mapping: Option<u32>,
}

/// Observe only policy control extensions on one supplied certificate.
/// No trust, constraint applicability, validity or path policy is decided.
pub fn inspect_certificate_policy_controls(certificate_der: &[u8]) -> Result<CertificatePolicyControls, Error> {
    use x509_cert::{Certificate, der::Decode, ext::pkix::{InhibitAnyPolicy, PolicyConstraints, PolicyMappings}};
    if certificate_der.len() > 1024 * 1024 {
        return Err(Error::new("Certificate is too large"));
    }
    let cert = Certificate::from_der(certificate_der).map_err(|_| Error::new("Invalid certificate"))?;
    let mappings = match cert.tbs_certificate.get::<PolicyMappings>() {
        Ok(None) => CertificateControl::Absent,
        Ok(Some((critical, mappings))) if !mappings.0.is_empty() => {
            let total = mappings.0.len();
            let mut seen = Vec::with_capacity(64);
            let mut examples = Vec::new();
            let mut repeated = 0;
            let mut any_policy = 0;
            for mapping in mappings.0.iter().take(64) {
                let pair = (mapping.issuer_domain_policy, mapping.subject_domain_policy);
                if seen.contains(&pair) {
                    repeated += 1;
                } else {
                    seen.push(pair);
                }
                let issuer = pair.0.to_string();
                let subject = pair.1.to_string();
                if issuer == "2.5.29.32.0" || subject == "2.5.29.32.0" {
                    any_policy += 1;
                }
                if examples.len() < 8 {
                    examples.push((issuer, subject));
                }
            }
            CertificateControl::Present {
                critical,
                value: CertificatePolicyMappings {
                    total,
                    inspected: total.min(64),
                    truncated: total > 64,
                    any_policy_pairs_inspected: any_policy,
                    repeated_pairs_inspected: repeated,
                    examples,
                },
            }
        }
        _ => CertificateControl::UnparsedOrDuplicate,
    };
    let constraints = match cert.tbs_certificate.get::<PolicyConstraints>() {
        Ok(None) => CertificateControl::Absent,
        Ok(Some((critical, value))) => CertificateControl::Present {
            critical,
            value: CertificatePolicyConstraints {
                require_explicit_policy: value.require_explicit_policy,
                inhibit_policy_mapping: value.inhibit_policy_mapping,
            },
        },
        Err(_) => CertificateControl::UnparsedOrDuplicate,
    };
    let inhibit_any_policy = match cert.tbs_certificate.get::<InhibitAnyPolicy>() {
        Ok(None) => CertificateControl::Absent,
        Ok(Some((critical, value))) => CertificateControl::Present {
            critical,
            value: value.0,
        },
        Err(_) => CertificateControl::UnparsedOrDuplicate,
    };
    Ok(CertificatePolicyControls {
        mappings,
        constraints,
        inhibit_any_policy,
    })
}

/// Untrusted certificate extension hints. No URI is fetched or validated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificateLocationHints {
    pub aia: LocationExtension,
    pub crl_distribution_points: LocationExtension,
    pub ocsp: LocationList,
    pub ca_issuers: LocationList,
    pub crl: LocationList,
    pub other_aia_methods: usize,
    pub scoped_crl_points: usize,
    pub alternate_crl_issuer_points: usize,
    pub other_crl_points: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationExtension {
    Absent,
    Parsed { critical: bool },
    Unsupported,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocationList {
    pub total_uris: usize,
    /// Up to eight complete URI strings, each at most 2048 bytes.
    pub examples: Vec<String>,
    pub omitted_uris: usize,
    pub non_uri_names: usize,
}

impl LocationList {
    fn record(&mut self, name: &x509_cert::ext::pkix::name::GeneralName) {
        use x509_cert::ext::pkix::name::GeneralName;
        match name {
            GeneralName::UniformResourceIdentifier(uri) if !uri.as_str().is_empty() => {
                self.total_uris += 1;
                if uri.as_str().len() <= 2048 && self.examples.len() < 8 {
                    self.examples.push(uri.as_str().to_string());
                } else {
                    self.omitted_uris += 1;
                }
            }
            _ => self.non_uri_names += 1,
        }
    }
}

/// Certificate facts at an explicitly supplied Unix time. These observations
/// do not validate the certificate's signature, path, or revocation status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignerCertificateFacts {
    pub sha256: [u8; 32],
    pub not_before: u64,
    pub not_after: u64,
    pub time_status: CertificateTime,
    pub key_usage: CertificateKeyUsage,
    /// True only for byte-for-byte equality with an explicitly supplied
    /// anchor certificate. This is not proof of a certificate path.
    pub identical_to_supplied_anchor: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CertificateTime {
    BeforeValidity,
    WithinValidity,
    AfterValidity,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CertificateKeyUsage {
    Absent,
    Present {
        digital_signature: bool,
        content_commitment: bool,
    },
}

/// Observations for one proposed issuer/child pair, not a validated path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificateLinkFacts {
    /// Exact ASN.1 name equality; RFC 5280 name matching is broader.
    pub issuer_name_exact: bool,
    pub issuer_ca: Option<bool>,
    pub issuer_path_length: Option<u8>,
    pub issuer_key_cert_sign: Option<bool>,
    pub child_signature: CertificateSignature,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CertificateSignature {
    Matches,
    Differs,
    Unsupported,
}

/// Facts observed in a caller-supplied CRL. They are not a revocation verdict:
/// issuer path, distribution point applicability, and trust remain unchecked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrlFacts {
    pub issuer_name_exact: bool,
    pub certificate_issuer_name_exact: bool,
    pub issuer_crl_sign: Option<bool>,
    pub signature: CertificateSignature,
    pub this_update: u64,
    pub next_update: Option<u64>,
    pub time_status: CrlTime,
    pub scope: CrlScope,
    pub scope_extensions: CrlScopeExtensions,
    pub authority_key: CrlAuthorityKeyFacts,
    /// Structural observation only; does not establish CRL applicability or trust.
    pub crl_number: CrlNumberObservation,
    /// A serial number match only. Meaning depends on scope, issuer and time.
    pub listed_revocation_time: Option<u64>,
    /// Claims on an entry with the same serial only; its issuer is not resolved.
    pub listed_entry_extensions: Option<CrlEntryClaims>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrlTime {
    NotYetIssued,
    WithinWindow,
    Expired,
    NoNextUpdate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrlScope {
    NoScopeExtensionsObserved,
    UnsupportedExtensions,
}

/// Untrusted syntax observations, not validation of profile constraints or CRL applicability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CrlExtensionObservation<T> {
    Absent,
    Malformed { critical: bool },
    Decoded { critical: bool, value: T },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrlScopeExtensions {
    /// The base CRL number is not compared with any other CRL.
    pub delta_indicator: CrlExtensionObservation<()>,
    pub issuing_distribution_point: CrlExtensionObservation<IssuingDistributionPointClaims>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuingDistributionPointClaims {
    pub distribution_point_present: bool,
    pub only_user_certificates: bool,
    pub only_ca_certificates: bool,
    pub reasons_present: bool,
    pub indirect_crl: bool,
    pub only_attribute_certificates: bool,
}

/// Untrusted claims from a matching serial; no revocation status is derived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrlEntryClaims {
    /// RFC 5280 CRLReason numeric value, including `removeFromCRL` (8).
    pub reason: CrlExtensionObservation<u32>,
    /// Seconds since the Unix epoch; independent of the entry revocation date.
    pub invalidity_date: CrlExtensionObservation<u64>,
    /// Presence only; indirect issuer inheritance is not evaluated.
    pub certificate_issuer_present: bool,
    pub other_extensions: usize,
}

/// Presence, criticality, and DER decoding of the CRL number extension.
/// No comparison with another CRL or issuer policy is performed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrlNumberObservation {
    Missing,
    NonCritical,
    Critical,
    MalformedNonCritical,
    MalformedCritical,
}

/// Literal, unauthenticated extension observations; no path or issuer selection is performed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrlAuthorityKeyFacts {
    pub crl_extension: IdentifierExtensionObservation,
    pub issuer_subject_key_extension: IdentifierExtensionObservation,
    pub key_identifiers: KeyIdentifierComparison,
    /// Presence only. These fields are not compared to the supplied certificate.
    pub authority_certificate_issuer_present: Option<bool>,
    pub authority_certificate_serial_present: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentifierExtensionObservation {
    Missing,
    NonCritical,
    Critical,
    MalformedNonCritical,
    MalformedCritical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyIdentifierComparison {
    NotComparable,
    EmptyIdentifier,
    Matches,
    Differs,
}

/// Inspect a supplied CRL at an explicit time without network or trust lookup.
/// Delta, indirect, and scoped CRLs are not interpreted; an absent serial is
/// never presented as a positive certificate-status decision.
pub fn inspect_crl(
    crl_der: &[u8],
    cert_der: &[u8],
    issuer_der: &[u8],
    reference_unix_seconds: u64,
) -> Result<CrlFacts, Error> {
    use rsa::{RsaPublicKey, pkcs1::DecodeRsaPublicKey, pkcs1v15, traits::PublicKeyParts};
    use x509_cert::{
        Certificate,
        crl::CertificateList,
        der::{Decode, Encode, asn1::GeneralizedTime},
        ext::pkix::{
            AuthorityKeyIdentifier, BaseCrlNumber, CrlNumber, CrlReason, IssuingDistributionPoint, KeyUsage,
            SubjectKeyIdentifier,
        },
    };
    if crl_der.len() > 8 * 1024 * 1024 || cert_der.len() > 1024 * 1024 || issuer_der.len() > 1024 * 1024 {
        return Err(Error::new("CRL inputs are too large"));
    }
    let crl = CertificateList::from_der(crl_der).map_err(|_| Error::new("Invalid CRL"))?;
    let cert = Certificate::from_der(cert_der).map_err(|_| Error::new("Invalid target certificate"))?;
    let issuer = Certificate::from_der(issuer_der).map_err(|_| Error::new("Invalid CRL issuer certificate"))?;
    let issuer_usage = issuer
        .tbs_certificate
        .get::<KeyUsage>()
        .map_err(|_| Error::new("Invalid or duplicate KeyUsage extension"))?
        .map(|(_, k)| k.crl_sign());
    let start = crl.tbs_cert_list.this_update.to_unix_duration().as_secs();
    let end = crl.tbs_cert_list.next_update.map(|t| t.to_unix_duration().as_secs());
    if end.is_some_and(|t| t < start) {
        return Err(Error::new("Invalid CRL validity interval"));
    }
    let time_status = if reference_unix_seconds < start {
        CrlTime::NotYetIssued
    } else {
        match end {
            Some(end) if reference_unix_seconds >= end => CrlTime::Expired,
            Some(_) => CrlTime::WithinWindow,
            None => CrlTime::NoNextUpdate,
        }
    };
    let mut scope = CrlScope::NoScopeExtensionsObserved;
    let mut crl_number = CrlNumberObservation::Missing;
    let mut crl_authority_key = None;
    let mut crl_authority_key_state = IdentifierExtensionObservation::Missing;
    let mut scope_extensions = CrlScopeExtensions {
        delta_indicator: CrlExtensionObservation::Absent,
        issuing_distribution_point: CrlExtensionObservation::Absent,
    };
    let mut extension_ids = std::collections::HashSet::new();
    for ext in crl.tbs_cert_list.crl_extensions.as_deref().unwrap_or(&[]) {
        let oid = ext.extn_id.to_string();
        if !extension_ids.insert(oid.clone()) {
            return Err(Error::new("Duplicate CRL extension"));
        }
        if oid == "2.5.29.20" {
            crl_number = match (ext.critical, CrlNumber::from_der(ext.extn_value.as_bytes()).is_ok()) {
                (false, true) => CrlNumberObservation::NonCritical,
                (true, true) => CrlNumberObservation::Critical,
                (false, false) => CrlNumberObservation::MalformedNonCritical,
                (true, false) => CrlNumberObservation::MalformedCritical,
            };
        }
        if oid == "2.5.29.35" {
            crl_authority_key = AuthorityKeyIdentifier::from_der(ext.extn_value.as_bytes()).ok();
            crl_authority_key_state = match (ext.critical, crl_authority_key.is_some()) {
                (false, true) => IdentifierExtensionObservation::NonCritical,
                (true, true) => IdentifierExtensionObservation::Critical,
                (false, false) => IdentifierExtensionObservation::MalformedNonCritical,
                (true, false) => IdentifierExtensionObservation::MalformedCritical,
            };
        }
        if oid == "2.5.29.27" {
            scope_extensions.delta_indicator = match BaseCrlNumber::from_der(ext.extn_value.as_bytes()) {
                Ok(_) => CrlExtensionObservation::Decoded {
                    critical: ext.critical,
                    value: (),
                },
                Err(_) => CrlExtensionObservation::Malformed { critical: ext.critical },
            };
        }
        if oid == "2.5.29.28" {
            scope_extensions.issuing_distribution_point =
                match IssuingDistributionPoint::from_der(ext.extn_value.as_bytes()) {
                    Ok(point) => CrlExtensionObservation::Decoded {
                        critical: ext.critical,
                        value: IssuingDistributionPointClaims {
                            distribution_point_present: point.distribution_point.is_some(),
                            only_user_certificates: point.only_contains_user_certs,
                            only_ca_certificates: point.only_contains_ca_certs,
                            reasons_present: point.only_some_reasons.is_some(),
                            indirect_crl: point.indirect_crl,
                            only_attribute_certificates: point.only_contains_attribute_certs,
                        },
                    },
                    Err(_) => CrlExtensionObservation::Malformed { critical: ext.critical },
                };
        }
        if ext.critical || !matches!(oid.as_str(), "2.5.29.20" | "2.5.29.35") {
            scope = CrlScope::UnsupportedExtensions;
        }
    }
    let mut ski = None;
    let mut ski_state = IdentifierExtensionObservation::Missing;
    let mut ski_seen = false;
    for ext in issuer.tbs_certificate.extensions.as_deref().unwrap_or(&[]) {
        if ext.extn_id.to_string() != "2.5.29.14" {
            continue;
        }
        if ski_seen {
            return Err(Error::new("Duplicate issuer SubjectKeyIdentifier extension"));
        }
        ski_seen = true;
        ski = SubjectKeyIdentifier::from_der(ext.extn_value.as_bytes()).ok();
        ski_state = match (ext.critical, ski.is_some()) {
            (false, true) => IdentifierExtensionObservation::NonCritical,
            (true, true) => IdentifierExtensionObservation::Critical,
            (false, false) => IdentifierExtensionObservation::MalformedNonCritical,
            (true, false) => IdentifierExtensionObservation::MalformedCritical,
        };
    }
    let key_identifiers = match (
        crl_authority_key.as_ref().and_then(|a| a.key_identifier.as_ref()),
        ski.as_ref(),
    ) {
        (Some(a), Some(b)) if a.as_bytes().is_empty() || b.0.as_bytes().is_empty() => {
            KeyIdentifierComparison::EmptyIdentifier
        }
        (Some(a), Some(b)) if a.as_bytes() == b.0.as_bytes() => KeyIdentifierComparison::Matches,
        (Some(_), Some(_)) => KeyIdentifierComparison::Differs,
        _ => KeyIdentifierComparison::NotComparable,
    };
    let authority_key = CrlAuthorityKeyFacts {
        crl_extension: crl_authority_key_state,
        issuer_subject_key_extension: ski_state,
        key_identifiers,
        authority_certificate_issuer_present: crl_authority_key.as_ref().map(|a| a.authority_cert_issuer.is_some()),
        authority_certificate_serial_present: crl_authority_key
            .as_ref()
            .map(|a| a.authority_cert_serial_number.is_some()),
    };
    let mut listed = None;
    let mut listed_entry_extensions = None;
    let mut serials = std::collections::HashSet::new();
    for entry in crl.tbs_cert_list.revoked_certificates.as_deref().unwrap_or(&[]) {
        if !serials.insert(entry.serial_number.as_bytes()) {
            return Err(Error::new("Duplicate serial number in CRL"));
        }
        if entry.crl_entry_extensions.as_ref().is_some_and(|ext| !ext.is_empty()) {
            scope = CrlScope::UnsupportedExtensions;
        }
        if entry.serial_number == cert.tbs_certificate.serial_number {
            listed = Some(entry.revocation_date.to_unix_duration().as_secs());
            let mut claims = CrlEntryClaims {
                reason: CrlExtensionObservation::Absent,
                invalidity_date: CrlExtensionObservation::Absent,
                certificate_issuer_present: false,
                other_extensions: 0,
            };
            let mut ids = std::collections::HashSet::new();
            for ext in entry.crl_entry_extensions.as_deref().unwrap_or(&[]) {
                let oid = ext.extn_id.to_string();
                if !ids.insert(oid.clone()) {
                    return Err(Error::new("Duplicate extension in matching CRL entry"));
                }
                match oid.as_str() {
                    "2.5.29.21" => {
                        claims.reason = match CrlReason::from_der(ext.extn_value.as_bytes()) {
                            Ok(reason) => CrlExtensionObservation::Decoded {
                                critical: ext.critical,
                                value: reason as u32,
                            },
                            Err(_) => CrlExtensionObservation::Malformed { critical: ext.critical },
                        }
                    }
                    "2.5.29.24" => {
                        claims.invalidity_date = match GeneralizedTime::from_der(ext.extn_value.as_bytes()) {
                            Ok(time) => CrlExtensionObservation::Decoded {
                                critical: ext.critical,
                                value: time.to_unix_duration().as_secs(),
                            },
                            Err(_) => CrlExtensionObservation::Malformed { critical: ext.critical },
                        }
                    }
                    "2.5.29.29" => claims.certificate_issuer_present = true,
                    _ => claims.other_extensions += 1,
                }
            }
            listed_entry_extensions = Some(claims);
        }
    }
    let algorithm = &crl.signature_algorithm;
    let spki = &issuer.tbs_certificate.subject_public_key_info;
    let null_or_absent = |p: &Option<x509_cert::der::asn1::Any>| {
        p.as_ref().is_none_or(|v| v.to_der().is_ok_and(|b| b == [0x05, 0x00]))
    };
    let supported = algorithm == &crl.tbs_cert_list.signature
        && rsa_x509_hash(&algorithm.oid.to_string()).is_some()
        && null_or_absent(&algorithm.parameters)
        && spki.algorithm.oid.to_string() == "1.2.840.113549.1.1.1"
        && null_or_absent(&spki.algorithm.parameters);
    let signature = if algorithm == &crl.tbs_cert_list.signature
        && algorithm.oid.to_string() == "1.2.840.113549.1.1.10"
    {
        let tbs = crl.tbs_cert_list.to_der().map_err(|_| Error::new("Invalid CRL body"))?;
        let raw = crl.signature.as_bytes().ok_or_else(|| Error::new("Invalid CRL signature"))?;
        inspect_rsa_pss_x509_signature(algorithm, spki, &tbs, raw)?
    } else if algorithm == &crl.tbs_cert_list.signature
        && matches!(algorithm.oid.to_string().as_str(), "1.2.840.10045.4.3.2" | "1.2.840.10045.4.3.3")
    {
        let tbs = crl.tbs_cert_list.to_der().map_err(|_| Error::new("Invalid CRL body"))?;
        let raw = crl.signature.as_bytes().ok_or_else(|| Error::new("Invalid CRL signature"))?;
        inspect_ecdsa_x509_signature(algorithm, spki, &tbs, raw)?
    } else if !supported {
        CertificateSignature::Unsupported
    } else {
        let key_bytes = spki
            .subject_public_key
            .as_bytes()
            .ok_or_else(|| Error::new("Invalid CRL issuer public key"))?;
        let key = RsaPublicKey::from_pkcs1_der(key_bytes).map_err(|_| Error::new("Invalid CRL issuer RSA key"))?;
        if !(2048..=8192).contains(&key.n().bits()) {
            CertificateSignature::Unsupported
        } else {
            let tbs = crl.tbs_cert_list.to_der().map_err(|_| Error::new("Invalid CRL body"))?;
            let raw = crl.signature.as_bytes().ok_or_else(|| Error::new("Invalid CRL signature"))?;
            match pkcs1v15::Signature::try_from(raw) {
                Ok(sig) if verify_rsa_sha2(rsa_x509_hash(&algorithm.oid.to_string()).unwrap(), key, &tbs, &sig) => {
                    CertificateSignature::Matches
                }
                _ => CertificateSignature::Differs,
            }
        }
    };
    Ok(CrlFacts {
        issuer_name_exact: crl.tbs_cert_list.issuer == issuer.tbs_certificate.subject,
        certificate_issuer_name_exact: cert.tbs_certificate.issuer == crl.tbs_cert_list.issuer,
        issuer_crl_sign: issuer_usage,
        signature,
        this_update: start,
        next_update: end,
        time_status,
        scope,
        scope_extensions,
        authority_key,
        crl_number,
        listed_revocation_time: listed,
        listed_entry_extensions,
    })
}

/// A proposed chain from the signer to a supplied anchor. Edges can have
/// mismatching or unsupported signatures; no trust or validity is implied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateCertificatePath {
    pub fingerprints_sha256: Vec<[u8; 32]>,
    pub links: Vec<CertificateLinkFacts>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidatePaths {
    pub paths: Vec<CandidateCertificatePath>,
    /// Search stopped at a depth, edge, or result limit. Even when false,
    /// RFC 5280's more general distinguished-name matching is not evaluated.
    pub truncated: bool,
}

/// Enumerate bounded candidate chains using exact ASN.1 issuer/subject names.
/// Inputs are caller-supplied DER; no network or system trust store is used.
/// These are diagnostic candidates, not validated paths. They must not be used
/// to infer signature validity, revocation status, or policy conformance.
pub fn find_candidate_certificate_paths(
    leaf: &[u8],
    intermediates: &[&[u8]],
    anchors: &[&[u8]],
) -> Result<CandidatePaths, Error> {
    use x509_cert::{Certificate, der::Decode};
    const MAX_CERTS: usize = 64;
    const MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;
    const MAX_DEPTH: usize = 8;
    const MAX_EDGES: usize = 512;
    const MAX_PATHS: usize = 32;
    if intermediates.len().saturating_add(anchors.len()).saturating_add(1) > MAX_CERTS {
        return Err(Error::new("Too many candidate certificates"));
    }
    let mut raw = Vec::new();
    raw.push(leaf);
    for &cert in intermediates.iter().chain(anchors.iter()) {
        if !raw.contains(&cert) {
            raw.push(cert);
        }
    }
    let total = raw
        .iter()
        .try_fold(0usize, |n, cert| n.checked_add(cert.len()))
        .ok_or_else(|| Error::new("Certificate inputs are too large"))?;
    if total > MAX_TOTAL_BYTES || raw.iter().any(|cert| cert.len() > 1024 * 1024) {
        return Err(Error::new("Certificate inputs are too large"));
    }
    let certs: Vec<_> = raw
        .iter()
        .map(|der| Certificate::from_der(der).map_err(|_| Error::new("Invalid candidate certificate")))
        .collect::<Result<_, _>>()?;
    let hashes: Vec<[u8; 32]> = raw.iter().map(|der| Sha256::digest(der).into()).collect();
    let mut pending = vec![(vec![0usize], Vec::<CertificateLinkFacts>::new())];
    let mut paths = Vec::new();
    let mut tested_edges = 0usize;
    let mut truncated = false;
    while let Some((path, links)) = pending.pop() {
        let current = *path.last().ok_or_else(|| Error::new("Empty candidate path"))?;
        if anchors.contains(&raw[current]) {
            paths.push(CandidateCertificatePath {
                fingerprints_sha256: path.iter().map(|&i| hashes[i]).collect(),
                links,
            });
            if paths.len() == MAX_PATHS {
                truncated |= !pending.is_empty();
                break;
            }
            continue;
        }
        if path.len() >= MAX_DEPTH {
            truncated = true;
            continue;
        }
        for i in (0..raw.len()).rev() {
            if path.contains(&i) || certs[current].tbs_certificate.issuer != certs[i].tbs_certificate.subject {
                continue;
            }
            if tested_edges == MAX_EDGES {
                truncated = true;
                break;
            }
            tested_edges += 1;
            let facts = inspect_certificate_link(raw[current], raw[i])?;
            let mut next_path = path.clone();
            next_path.push(i);
            let mut next_links = links.clone();
            next_links.push(facts);
            pending.push((next_path, next_links));
        }
        if tested_edges == MAX_EDGES {
            truncated = true;
            break;
        }
    }
    Ok(CandidatePaths { paths, truncated })
}

/// Inspect one child and proposed issuer certificate, supplied as DER.
/// This checks RSA PKCS#1 SHA-256/384/512, a fixed RSA-PSS SHA-256 subset,
/// and ECDSA P-256/SHA-256 or P-384/SHA-384. It does not evaluate
/// time, revocation, policies, name constraints, anchor trust, or a path.
pub fn inspect_certificate_link(child_der: &[u8], issuer_der: &[u8]) -> Result<CertificateLinkFacts, Error> {
    use rsa::{RsaPublicKey, pkcs1::DecodeRsaPublicKey, pkcs1v15, traits::PublicKeyParts};
    use x509_cert::{
        Certificate,
        der::{Decode, Encode},
        ext::pkix::{BasicConstraints, KeyUsage},
    };
    if child_der.len() > 1024 * 1024 || issuer_der.len() > 1024 * 1024 {
        return Err(Error::new("Certificate is too large"));
    }
    let child = Certificate::from_der(child_der).map_err(|_| Error::new("Invalid child certificate"))?;
    let issuer = Certificate::from_der(issuer_der).map_err(|_| Error::new("Invalid issuer certificate"))?;
    let constraints = issuer
        .tbs_certificate
        .get::<BasicConstraints>()
        .map_err(|_| Error::new("Invalid or duplicate BasicConstraints extension"))?;
    let usage = issuer
        .tbs_certificate
        .get::<KeyUsage>()
        .map_err(|_| Error::new("Invalid or duplicate KeyUsage extension"))?;
    let spki = &issuer.tbs_certificate.subject_public_key_info;
    let algorithm = &child.signature_algorithm;
    let null_or_absent = |params: &Option<x509_cert::der::asn1::Any>| {
        params.as_ref().is_none_or(|p| p.to_der().is_ok_and(|v| v == [0x05, 0x00]))
    };
    let supported = algorithm == &child.tbs_certificate.signature
        && rsa_x509_hash(&algorithm.oid.to_string()).is_some()
        && null_or_absent(&algorithm.parameters)
        && spki.algorithm.oid.to_string() == "1.2.840.113549.1.1.1"
        && null_or_absent(&spki.algorithm.parameters);
    let child_signature = if algorithm == &child.tbs_certificate.signature
        && algorithm.oid.to_string() == "1.2.840.113549.1.1.10"
    {
        let tbs = child.tbs_certificate.to_der().map_err(|_| Error::new("Invalid certificate body"))?;
        let raw = child.signature.as_bytes().ok_or_else(|| Error::new("Invalid certificate signature"))?;
        inspect_rsa_pss_x509_signature(algorithm, spki, &tbs, raw)?
    } else if algorithm == &child.tbs_certificate.signature
        && matches!(algorithm.oid.to_string().as_str(), "1.2.840.10045.4.3.2" | "1.2.840.10045.4.3.3")
    {
        let tbs = child.tbs_certificate.to_der().map_err(|_| Error::new("Invalid certificate body"))?;
        let raw = child.signature.as_bytes().ok_or_else(|| Error::new("Invalid certificate signature"))?;
        inspect_ecdsa_x509_signature(algorithm, spki, &tbs, raw)?
    } else if !supported {
        CertificateSignature::Unsupported
    } else {
        let key_bytes = spki
            .subject_public_key
            .as_bytes()
            .ok_or_else(|| Error::new("Invalid issuer public key"))?;
        let key = RsaPublicKey::from_pkcs1_der(key_bytes).map_err(|_| Error::new("Invalid issuer RSA key"))?;
        if !(2048..=8192).contains(&key.n().bits()) {
            CertificateSignature::Unsupported
        } else {
            let tbs = child.tbs_certificate.to_der().map_err(|_| Error::new("Invalid certificate body"))?;
            let raw = child.signature.as_bytes().ok_or_else(|| Error::new("Invalid certificate signature"))?;
            match pkcs1v15::Signature::try_from(raw) {
                Ok(sig) if verify_rsa_sha2(rsa_x509_hash(&algorithm.oid.to_string()).unwrap(), key, &tbs, &sig) => {
                    CertificateSignature::Matches
                }
                _ => CertificateSignature::Differs,
            }
        }
    };
    Ok(CertificateLinkFacts {
        issuer_name_exact: child.tbs_certificate.issuer == issuer.tbs_certificate.subject,
        issuer_ca: constraints.as_ref().map(|(_, c)| c.ca),
        issuer_path_length: constraints.and_then(|(_, c)| c.path_len_constraint),
        issuer_key_cert_sign: usage.map(|(_, u)| u.key_cert_sign()),
        child_signature,
    })
}

fn ds_elements(doc: &Document, parent: NodeId, name: &str) -> Vec<NodeId> {
    doc.elements(parent)
        .filter(|&n| doc.namespace(n) == Some(NS_DSIG) && doc.local_name(n) == name)
        .collect()
}

pub(crate) fn extract_single_embedded_certificate_from_doc(doc: &Document) -> Result<Vec<u8>, Error> {
    let root = doc.root_element().ok_or_else(|| Error::new("Empty signature"))?;
    if doc.namespace(root) != Some(NS_DSIG) || doc.local_name(root) != "Signature" {
        return Err(Error::new("Invalid signature root"));
    }
    let keyinfo = ds_elements(doc, root, "KeyInfo");
    if keyinfo.len() != 1 {
        return Err(Error::new("Expected one KeyInfo"));
    }
    let data = ds_elements(doc, keyinfo[0], "X509Data");
    if data.len() != 1 {
        return Err(Error::new("Expected one X509Data"));
    }
    let certs = ds_elements(doc, data[0], "X509Certificate");
    if certs.len() != 1 || doc.elements(certs[0]).next().is_some() {
        return Err(Error::new("Expected one signing certificate"));
    }
    decode_strict_base64(&doc.text(certs[0]))
        .filter(|v| v.len() <= 1024 * 1024)
        .ok_or_else(|| Error::new("Invalid certificate encoding"))
}

/// Extract one embedded certificate. Its identity and trust are not verified.
pub fn extract_single_embedded_certificate(package: &Package, signature_part: &str) -> Result<Vec<u8>, Error> {
    let bytes = package.read(signature_part)?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err(Error::new("Signature XML is too large"));
    }
    let doc = Document::parse(&bytes).map_err(|_| Error::new("Invalid signature XML"))?;
    extract_single_embedded_certificate_from_doc(&doc)
}

/// Inspect one embedded certificate at the caller's explicit reference time.
/// No system clock, network access, path building, or revocation check is used.
pub fn inspect_signer_certificate(
    package: &Package,
    signature_part: &str,
    reference_unix_seconds: u64,
    anchor_der: &[&[u8]],
) -> Result<SignerCertificateFacts, Error> {
    use x509_cert::{Certificate, der::Decode, ext::pkix::KeyUsage};
    let der = extract_single_embedded_certificate(package, signature_part)?;
    let cert = Certificate::from_der(&der).map_err(|_| Error::new("Invalid signing certificate"))?;
    let before = cert.tbs_certificate.validity.not_before.to_unix_duration().as_secs();
    let after = cert.tbs_certificate.validity.not_after.to_unix_duration().as_secs();
    if before > after {
        return Err(Error::new("Invalid certificate validity interval"));
    }
    let time_status = if reference_unix_seconds < before {
        CertificateTime::BeforeValidity
    } else if reference_unix_seconds > after {
        CertificateTime::AfterValidity
    } else {
        CertificateTime::WithinValidity
    };
    let usage = cert
        .tbs_certificate
        .get::<KeyUsage>()
        .map_err(|_| Error::new("Invalid or duplicate KeyUsage extension"))?;
    let key_usage = match usage {
        None => CertificateKeyUsage::Absent,
        Some((_, value)) => CertificateKeyUsage::Present {
            digital_signature: value.digital_signature(),
            content_commitment: value.non_repudiation(),
        },
    };
    Ok(SignerCertificateFacts {
        sha256: Sha256::digest(&der).into(),
        not_before: before,
        not_after: after,
        time_status,
        key_usage,
        identical_to_supplied_anchor: anchor_der.contains(&der.as_slice()),
    })
}

/// Read untrusted AIA and CRL distribution-point hints from a DER certificate.
/// This does not fetch URLs, validate the certificate, or determine revocation.
pub fn inspect_certificate_location_hints(certificate_der: &[u8]) -> Result<CertificateLocationHints, Error> {
    use x509_cert::{
        Certificate,
        der::Decode,
        ext::pkix::{AuthorityInfoAccessSyntax, CrlDistributionPoints, name::DistributionPointName},
    };
    if certificate_der.len() > 1024 * 1024 {
        return Err(Error::new("Certificate is too large"));
    }
    let cert = Certificate::from_der(certificate_der).map_err(|_| Error::new("Invalid certificate"))?;
    let mut hints = CertificateLocationHints {
        aia: LocationExtension::Absent,
        crl_distribution_points: LocationExtension::Absent,
        ocsp: LocationList::default(),
        ca_issuers: LocationList::default(),
        crl: LocationList::default(),
        other_aia_methods: 0,
        scoped_crl_points: 0,
        alternate_crl_issuer_points: 0,
        other_crl_points: 0,
    };
    match cert.tbs_certificate.get::<AuthorityInfoAccessSyntax>() {
        Ok(Some((critical, access))) if !access.0.is_empty() => {
            hints.aia = LocationExtension::Parsed { critical };
            for item in &access.0 {
                match item.access_method.to_string().as_str() {
                    "1.3.6.1.5.5.7.48.1" => hints.ocsp.record(&item.access_location),
                    "1.3.6.1.5.5.7.48.2" => hints.ca_issuers.record(&item.access_location),
                    _ => hints.other_aia_methods += 1,
                }
            }
        }
        Ok(None) => (),
        _ => hints.aia = LocationExtension::Unsupported,
    }
    match cert.tbs_certificate.get::<CrlDistributionPoints>() {
        Ok(Some((critical, points))) if !points.0.is_empty() => {
            hints.crl_distribution_points = LocationExtension::Parsed { critical };
            for point in &points.0 {
                if point.reasons.is_some() {
                    hints.scoped_crl_points += 1;
                }
                if point.crl_issuer.is_some() {
                    hints.alternate_crl_issuer_points += 1;
                }
                match &point.distribution_point {
                    Some(DistributionPointName::FullName(names)) if !names.is_empty() => {
                        for name in names {
                            hints.crl.record(name);
                        }
                    }
                    _ => hints.other_crl_points += 1,
                }
            }
        }
        Ok(None) => (),
        _ => hints.crl_distribution_points = LocationExtension::Unsupported,
    }
    Ok(hints)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zip::{EntryMeta, Writer};

    fn package_with_sig(xml: &[u8]) -> Package {
        let mut zip = Writer::new();
        zip.add("[Content_Types].xml", EntryMeta::new(), b"<Types/>").unwrap();
        zip.add("_rels/.rels", EntryMeta::new(), b"<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"/>").unwrap();
        zip.add("sig.xml", EntryMeta::new(), xml).unwrap();
        Package::open(zip.finish().unwrap()).unwrap()
    }

    #[test]
    fn policy_control_observations_do_not_apply_constraints() {
        use x509_cert::{
            Certificate,
            der::{Decode, Encode, asn1::{ObjectIdentifier, OctetString}},
            ext::pkix::{PolicyMapping, PolicyMappings},
        };
        let der = include_bytes!("../../tests/fixtures/signatures/policy-controls.der");
        let facts = inspect_certificate_policy_controls(der).unwrap();
        assert_eq!(
            facts.mappings,
            CertificateControl::Present {
                critical: true,
                value: CertificatePolicyMappings {
                    total: 1,
                    inspected: 1,
                    truncated: false,
                    any_policy_pairs_inspected: 0,
                    repeated_pairs_inspected: 0,
                    examples: vec![("1.2.3.4".into(), "1.2.3.5".into())],
                },
            }
        );
        assert_eq!(
            facts.constraints,
            CertificateControl::Present {
                critical: true,
                value: CertificatePolicyConstraints {
                    require_explicit_policy: Some(2),
                    inhibit_policy_mapping: Some(3),
                },
            }
        );
        assert_eq!(facts.inhibit_any_policy, CertificateControl::Present { critical: true, value: 4 });
        let absent = inspect_certificate_policy_controls(include_bytes!("../../tests/fixtures/signatures/ocsp-leaf.der")).unwrap();
        assert_eq!(absent.mappings, CertificateControl::Absent);
        assert_eq!(absent.constraints, CertificateControl::Absent);
        assert_eq!(absent.inhibit_any_policy, CertificateControl::Absent);
        assert!(inspect_certificate_policy_controls(b"bad").is_err());
        assert!(inspect_certificate_policy_controls(&vec![0; 1024 * 1024 + 1]).is_err());
        let mut cert = Certificate::from_der(der.as_slice()).unwrap();
        let extensions = cert.tbs_certificate.extensions.as_mut().unwrap();
        let constraints = extensions.iter().find(|ext| ext.extn_id.to_string() == "2.5.29.36").unwrap().clone();
        extensions.push(constraints);
        let facts = inspect_certificate_policy_controls(&cert.to_der().unwrap()).unwrap();
        assert_eq!(facts.constraints, CertificateControl::UnparsedOrDuplicate);
        assert!(matches!(facts.mappings, CertificateControl::Present { .. }));
        let mut cert = Certificate::from_der(der.as_slice()).unwrap();
        let extensions = cert.tbs_certificate.extensions.as_mut().unwrap();
        extensions
            .iter_mut()
            .find(|ext| ext.extn_id.to_string() == "2.5.29.54")
            .unwrap()
            .extn_value = OctetString::new(vec![0x02, 0x01, 0xff]).unwrap();
        let facts = inspect_certificate_policy_controls(&cert.to_der().unwrap()).unwrap();
        assert_eq!(facts.inhibit_any_policy, CertificateControl::UnparsedOrDuplicate);
        assert!(matches!(facts.constraints, CertificateControl::Present { .. }));
        let ext = cert
            .tbs_certificate
            .extensions
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|ext| ext.extn_id.to_string() == "2.5.29.54")
            .unwrap();
        ext.extn_value = OctetString::new(vec![0x02, 0x05, 0x01, 0x00, 0x00, 0x00, 0x00]).unwrap();
        assert_eq!(
            inspect_certificate_policy_controls(&cert.to_der().unwrap()).unwrap().inhibit_any_policy,
            CertificateControl::UnparsedOrDuplicate
        );
        let mut cert = Certificate::from_der(der.as_slice()).unwrap();
        let mut mappings = cert.tbs_certificate.get::<PolicyMappings>().unwrap().unwrap().1;
        let pair = PolicyMapping {
            issuer_domain_policy: ObjectIdentifier::new_unwrap("2.5.29.32.0"),
            subject_domain_policy: ObjectIdentifier::new_unwrap("1.2.3.4"),
        };
        for _ in 0..65 {
            mappings.0.push(pair.clone());
        }
        let ext = cert
            .tbs_certificate
            .extensions
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|ext| ext.extn_id.to_string() == "2.5.29.33")
            .unwrap();
        ext.extn_value = OctetString::new(mappings.to_der().unwrap()).unwrap();
        let facts = inspect_certificate_policy_controls(&cert.to_der().unwrap()).unwrap();
        assert!(matches!(
            facts.mappings,
            CertificateControl::Present {
                value: CertificatePolicyMappings {
                    total: 66,
                    inspected: 64,
                    truncated: true,
                    any_policy_pairs_inspected: 63,
                    repeated_pairs_inspected: 62,
                    ..
                },
                ..
            }
        ));
        if let CertificateControl::Present { value, .. } = facts.mappings {
            assert_eq!(value.examples.len(), 8);
        }
        mappings.0.clear();
        let ext = cert
            .tbs_certificate
            .extensions
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|ext| ext.extn_id.to_string() == "2.5.29.33")
            .unwrap();
        ext.extn_value = OctetString::new(mappings.to_der().unwrap()).unwrap();
        assert_eq!(
            inspect_certificate_policy_controls(&cert.to_der().unwrap()).unwrap().mappings,
            CertificateControl::UnparsedOrDuplicate
        );
    }

    #[test]
    fn certificate_policy_observations_are_bounded_and_untrusted() {
        use x509_cert::{
            Certificate,
            der::{Decode, Encode, asn1::OctetString},
            ext::pkix::CertificatePolicies,
        };
        let der = include_bytes!("../../tests/fixtures/signatures/certificate-policies.der");
        let facts = inspect_certificate_policies(der).unwrap();
        assert_eq!(
            facts,
            CertificatePolicyObservations::Present {
                critical: true,
                total: 2,
                inspected: 2,
                truncated: false,
                repeated_oid_entries_inspected: 0,
                any_policy_inspected: true,
                qualifier_entries_inspected: 1,
                empty_qualifier_sequences_inspected: 0,
                examples: vec!["1.2.3.4.5".into(), "2.5.29.32.0".into()],
            }
        );
        assert_eq!(
            inspect_certificate_policies(include_bytes!("../../tests/fixtures/signatures/ocsp-leaf.der")).unwrap(),
            CertificatePolicyObservations::Absent
        );
        assert!(inspect_certificate_policies(b"bad").is_err());
        assert!(inspect_certificate_policies(&vec![0; 1024 * 1024 + 1]).is_err());
        let mut cert = Certificate::from_der(der.as_slice()).unwrap();
        let extensions = cert.tbs_certificate.extensions.as_mut().unwrap();
        extensions.push(extensions[0].clone());
        assert_eq!(
            inspect_certificate_policies(&cert.to_der().unwrap()).unwrap(),
            CertificatePolicyObservations::InvalidOrDuplicateExtension
        );
        let mut cert = Certificate::from_der(der.as_slice()).unwrap();
        cert.tbs_certificate.extensions.as_mut().unwrap()[0].extn_value = OctetString::new(vec![0xff]).unwrap();
        assert_eq!(
            inspect_certificate_policies(&cert.to_der().unwrap()).unwrap(),
            CertificatePolicyObservations::InvalidOrDuplicateExtension
        );
        let mut cert = Certificate::from_der(der.as_slice()).unwrap();
        let mut policies = cert.tbs_certificate.get::<CertificatePolicies>().unwrap().unwrap().1;
        let repeated = policies.0[0].clone();
        for _ in 0..64 {
            policies.0.push(repeated.clone());
        }
        cert.tbs_certificate.extensions.as_mut().unwrap()[0].extn_value = OctetString::new(policies.to_der().unwrap()).unwrap();
        let overflow = inspect_certificate_policies(&cert.to_der().unwrap()).unwrap();
        assert!(matches!(
            overflow,
            CertificatePolicyObservations::Present {
                total: 66,
                inspected: 64,
                truncated: true,
                repeated_oid_entries_inspected: 62,
                qualifier_entries_inspected: 63,
                ..
            }
        ));
        if let CertificatePolicyObservations::Present { examples, .. } = overflow {
            assert_eq!(examples.len(), 8);
        }
        policies.0.clear();
        cert.tbs_certificate.extensions.as_mut().unwrap()[0].extn_value = OctetString::new(policies.to_der().unwrap()).unwrap();
        assert_eq!(
            inspect_certificate_policies(&cert.to_der().unwrap()).unwrap(),
            CertificatePolicyObservations::InvalidOrDuplicateExtension
        );
    }

    #[test]
    fn certificate_location_hints_are_bounded_and_not_revocation_decisions() {
        use x509_cert::{Certificate, der::{Decode, Encode, asn1::OctetString}};
        let der = include_bytes!("../../tests/fixtures/signatures/location-hints.der");
        let hints = inspect_certificate_location_hints(der).unwrap();
        assert_eq!(hints.aia, LocationExtension::Parsed { critical: false });
        assert_eq!(hints.crl_distribution_points, LocationExtension::Parsed { critical: false });
        assert_eq!(hints.ocsp.total_uris, 1);
        assert_eq!(hints.ocsp.examples, ["http://ocsp.example.invalid/status"]);
        assert_eq!(hints.ocsp.non_uri_names, 1);
        assert_eq!(hints.ca_issuers.examples, ["https://ca.example.invalid/issuer.der"]);
        assert_eq!(hints.crl.total_uris, 2);
        assert_eq!(hints.crl.non_uri_names, 1);
        assert_eq!(hints.other_aia_methods, 1);
        assert_eq!((hints.scoped_crl_points, hints.alternate_crl_issuer_points, hints.other_crl_points), (1, 1, 1));
        let overflow = inspect_certificate_location_hints(include_bytes!("../../tests/fixtures/signatures/location-hints-overflow.der")).unwrap();
        assert_eq!(overflow.ocsp.total_uris, 11);
        assert_eq!(overflow.ocsp.examples.len(), 8);
        assert_eq!(overflow.ocsp.omitted_uris, 3);
        assert!(overflow.ocsp.examples.iter().all(|uri| uri.len() <= 2048));
        assert_eq!(overflow.crl_distribution_points, LocationExtension::Absent);
        let absent = inspect_certificate_location_hints(include_bytes!("../../tests/fixtures/signatures/ec-ca.der")).unwrap();
        assert_eq!(absent.aia, LocationExtension::Absent);
        assert_eq!(absent.crl_distribution_points, LocationExtension::Absent);
        assert!(inspect_certificate_location_hints(b"bad").is_err());
        let mut cert = Certificate::from_der(der.as_slice()).unwrap();
        let extensions = cert.tbs_certificate.extensions.as_mut().unwrap();
        let aia = extensions.iter().find(|e| e.extn_id.to_string() == "1.3.6.1.5.5.7.1.1").unwrap().clone();
        extensions.push(aia);
        let duplicate = inspect_certificate_location_hints(&cert.to_der().unwrap()).unwrap();
        assert_eq!(duplicate.aia, LocationExtension::Unsupported);
        assert_eq!(duplicate.ocsp.total_uris, 0);
        assert_eq!(duplicate.crl_distribution_points, LocationExtension::Parsed { critical: false });
        let mut cert = Certificate::from_der(der.as_slice()).unwrap();
        let extensions = cert.tbs_certificate.extensions.as_mut().unwrap();
        extensions.iter_mut().find(|e| e.extn_id.to_string() == "2.5.29.31").unwrap().extn_value =
            OctetString::new(vec![0xff]).unwrap();
        let malformed = inspect_certificate_location_hints(&cert.to_der().unwrap()).unwrap();
        assert_eq!(malformed.crl_distribution_points, LocationExtension::Unsupported);
        assert_eq!(malformed.aia, LocationExtension::Parsed { critical: false });
        let mut cert = Certificate::from_der(der.as_slice()).unwrap();
        cert.tbs_certificate
            .extensions
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|e| e.extn_id.to_string() == "1.3.6.1.5.5.7.1.1")
            .unwrap()
            .critical = true;
        assert_eq!(
            inspect_certificate_location_hints(&cert.to_der().unwrap()).unwrap().aia,
            LocationExtension::Parsed { critical: true }
        );
    }

    #[test]
    fn certificate_facts_use_explicit_time_and_exact_anchor_bytes() {
        let xml = include_str!("../../tests/fixtures/signatures/rsa-sha256-synthetic.xml");
        let pkg = package_with_sig(xml.as_bytes());
        let first = inspect_signer_certificate(&pkg, "sig.xml", 0, &[]).unwrap();
        assert_eq!(first.time_status, CertificateTime::BeforeValidity);
        assert!(!first.identical_to_supplied_anchor);
        let at_start = inspect_signer_certificate(&pkg, "sig.xml", first.not_before, &[]).unwrap();
        assert_eq!(at_start.time_status, CertificateTime::WithinValidity);
        assert_eq!(
            inspect_signer_certificate(&pkg, "sig.xml", first.not_after, &[]).unwrap().time_status,
            CertificateTime::WithinValidity
        );
        assert_eq!(
            inspect_signer_certificate(&pkg, "sig.xml", first.not_after + 1, &[]).unwrap().time_status,
            CertificateTime::AfterValidity
        );
        let doc = crate::XmlDocument::parse(xml.as_bytes()).unwrap();
        let root = doc.root_element().unwrap();
        let node = doc
            .descendants(root)
            .into_iter()
            .find(|&n| doc.local_name(n) == "X509Certificate")
            .unwrap();
        let der = crate::base64::decode(&doc.text(node)).unwrap();
        let facts = inspect_signer_certificate(&pkg, "sig.xml", first.not_before, &[&der]).unwrap();
        assert!(facts.identical_to_supplied_anchor);
        assert_eq!(facts.sha256.as_slice(), Sha256::digest(&der).as_slice());
        let unrelated = b"not an anchor";
        assert!(
            !inspect_signer_certificate(&pkg, "sig.xml", first.not_before, &[unrelated])
                .unwrap()
                .identical_to_supplied_anchor
        );
        for (cert, expected) in [
            (
                include_bytes!("../../tests/fixtures/signatures/digital-signature.der").as_slice(),
                CertificateKeyUsage::Present {
                    digital_signature: true,
                    content_commitment: true,
                },
            ),
            (
                include_bytes!("../../tests/fixtures/signatures/encipherment-only.der").as_slice(),
                CertificateKeyUsage::Present {
                    digital_signature: false,
                    content_commitment: false,
                },
            ),
        ] {
            let changed = xml.replace(&doc.text(node), &crate::base64::encode(cert));
            let changed_pkg = package_with_sig(changed.as_bytes());
            assert_eq!(inspect_signer_certificate(&changed_pkg, "sig.xml", 0, &[]).unwrap().key_usage, expected);
        }
    }

    #[test]
    fn certificate_link_does_not_conflate_matching_names_and_signatures() {
        let leaf = include_bytes!("../../tests/fixtures/signatures/issuer-signed-leaf.der");
        let issuer = include_bytes!("../../tests/fixtures/signatures/issuer.der");
        let other = include_bytes!("../../tests/fixtures/signatures/other-issuer.der");
        let facts = inspect_certificate_link(leaf, issuer).unwrap();
        assert!(facts.issuer_name_exact);
        assert_eq!(facts.issuer_ca, Some(true));
        assert_eq!(facts.issuer_path_length, Some(0));
        assert_eq!(facts.issuer_key_cert_sign, Some(true));
        assert_eq!(facts.child_signature, CertificateSignature::Matches);
        let facts = inspect_certificate_link(leaf, other).unwrap();
        assert!(facts.issuer_name_exact);
        assert_eq!(facts.child_signature, CertificateSignature::Differs);
        let facts = inspect_certificate_link(leaf, leaf).unwrap();
        assert!(!facts.issuer_name_exact);
        assert_eq!(facts.issuer_ca, Some(false));
        assert_eq!(facts.issuer_key_cert_sign, Some(false));
        assert!(inspect_certificate_link(b"bad", issuer).is_err());
    }

    #[test]
    fn certificate_path_candidates_are_bounded_and_not_trust_verdicts() {
        let leaf = include_bytes!("../../tests/fixtures/signatures/issuer-signed-leaf.der");
        let issuer = include_bytes!("../../tests/fixtures/signatures/issuer.der");
        let other = include_bytes!("../../tests/fixtures/signatures/other-issuer.der");
        let result = find_candidate_certificate_paths(leaf, &[], &[issuer, other, issuer]).unwrap();
        assert!(!result.truncated);
        assert_eq!(result.paths.len(), 2);
        assert_eq!(result.paths[0].links[0].child_signature, CertificateSignature::Matches);
        assert_eq!(result.paths[1].links[0].child_signature, CertificateSignature::Differs);
        assert_eq!(result.paths[0].fingerprints_sha256.len(), 2);
        let unknown = find_candidate_certificate_paths(leaf, &[issuer], &[]).unwrap();
        assert!(unknown.paths.is_empty());
        assert!(!unknown.truncated);
        let direct = find_candidate_certificate_paths(leaf, &[], &[leaf]).unwrap();
        assert_eq!(direct.paths.len(), 1);
        assert!(direct.paths[0].links.is_empty());
        let too_many = vec![issuer.as_slice(); 64];
        assert!(find_candidate_certificate_paths(leaf, &too_many, &[]).is_err());
        assert!(find_candidate_certificate_paths(leaf, &[b"bad"], &[]).is_err());
        let many: Vec<Vec<u8>> = (0u8..35)
            .map(|i| {
                let mut cert = issuer.to_vec();
                let last = cert.len() - 1;
                cert[last] = i;
                cert
            })
            .collect();
        let refs: Vec<&[u8]> = many.iter().map(Vec::as_slice).collect();
        let limited = find_candidate_certificate_paths(leaf, &[], &refs).unwrap();
        assert_eq!(limited.paths.len(), 32);
        assert!(limited.truncated);
    }

    #[test]
    fn rsa_sha384_and_sha512_cert_and_crl_observations() {
        use x509_cert::{Certificate, crl::CertificateList, der::{Decode, Encode, asn1::Any}};
        let ca = include_bytes!("../../tests/fixtures/signatures/rsa-sha2-ca.der");
        let other = include_bytes!("../../tests/fixtures/signatures/issuer.der");
        for (leaf, crl) in [
            (
                include_bytes!("../../tests/fixtures/signatures/rsa-sha384-leaf.der").as_slice(),
                include_bytes!("../../tests/fixtures/signatures/rsa-sha384.crl.der").as_slice(),
            ),
            (
                include_bytes!("../../tests/fixtures/signatures/rsa-sha512-leaf.der").as_slice(),
                include_bytes!("../../tests/fixtures/signatures/rsa-sha512.crl.der").as_slice(),
            ),
        ] {
            let facts = inspect_certificate_link(leaf, ca).unwrap();
            assert!(facts.issuer_name_exact);
            assert_eq!(facts.child_signature, CertificateSignature::Matches);
            assert_eq!(inspect_certificate_link(leaf, other).unwrap().child_signature, CertificateSignature::Differs);
            let mut bad_cert = Certificate::from_der(leaf).unwrap();
            bad_cert.signature_algorithm.parameters = Some(Any::new(x509_cert::der::Tag::Integer, vec![1]).unwrap());
            bad_cert.tbs_certificate.signature.parameters = bad_cert.signature_algorithm.parameters.clone();
            assert_eq!(inspect_certificate_link(&bad_cert.to_der().unwrap(), ca).unwrap().child_signature, CertificateSignature::Unsupported);
            assert_eq!(inspect_crl(crl, leaf, ca, 0).unwrap().signature, CertificateSignature::Matches);
            assert_eq!(inspect_crl(crl, leaf, other, 0).unwrap().signature, CertificateSignature::Differs);
            let mut damaged = crl.to_vec();
            let last = damaged.len() - 1;
            damaged[last] ^= 1;
            assert_eq!(inspect_crl(&damaged, leaf, ca, 0).unwrap().signature, CertificateSignature::Differs);
            let mut bad_crl = CertificateList::from_der(crl).unwrap();
            bad_crl.signature_algorithm.parameters = Some(Any::new(x509_cert::der::Tag::Integer, vec![1]).unwrap());
            bad_crl.tbs_cert_list.signature.parameters = bad_crl.signature_algorithm.parameters.clone();
            assert_eq!(inspect_crl(&bad_crl.to_der().unwrap(), leaf, ca, 0).unwrap().signature, CertificateSignature::Unsupported);
        }
    }

    #[test]
    fn rsa_pss_certificate_and_crl_require_supported_parameters() {
        use x509_cert::{Certificate, crl::CertificateList, der::{Decode, Encode, asn1::{Any, ObjectIdentifier}}};
        let ca = include_bytes!("../../tests/fixtures/signatures/pss-ca.der");
        let other = include_bytes!("../../tests/fixtures/signatures/pss-other.der");
        let leaf = include_bytes!("../../tests/fixtures/signatures/pss-normal-leaf.der");
        let crl = include_bytes!("../../tests/fixtures/signatures/pss-normal.crl.der");
        let facts = inspect_certificate_link(leaf, ca).unwrap();
        assert!(facts.issuer_name_exact);
        assert_eq!(facts.child_signature, CertificateSignature::Matches);
        let parsed_child = Certificate::from_der(leaf.as_slice()).unwrap();
        let parsed_ca = Certificate::from_der(ca.as_slice()).unwrap();
        let mut alternative = parsed_child.signature_algorithm.clone();
        let encoded = alternative.parameters.as_ref().unwrap().to_der().unwrap();
        let mut parameters = rsa::pkcs1::RsaPssParams::from_der(&encoded).unwrap();
        parameters.hash.parameters = None;
        parameters.mask_gen.parameters.as_mut().unwrap().parameters = None;
        alternative.parameters = Some(Any::encode_from(&parameters).unwrap());
        let body = parsed_child.tbs_certificate.to_der().unwrap();
        let signature = parsed_child.signature.as_bytes().unwrap();
        assert_eq!(
            inspect_rsa_pss_x509_signature(&alternative, &parsed_ca.tbs_certificate.subject_public_key_info, &body, signature).unwrap(),
            CertificateSignature::Matches
        );
        let mut explicit_trailer = encoded.clone();
        assert!(explicit_trailer[1] < 0x80);
        explicit_trailer[1] += 5;
        explicit_trailer.extend_from_slice(&[0xa3, 0x03, 0x02, 0x01, 0x01]);
        alternative.parameters = Some(Any::from_der(&explicit_trailer).unwrap());
        assert_eq!(
            inspect_rsa_pss_x509_signature(&alternative, &parsed_ca.tbs_certificate.subject_public_key_info, &body, signature).unwrap(),
            CertificateSignature::Matches
        );
        assert!(inspect_certificate_link(leaf, other).unwrap().issuer_name_exact);
        assert_eq!(inspect_certificate_link(leaf, other).unwrap().child_signature, CertificateSignature::Differs);
        for unsupported in [
            include_bytes!("../../tests/fixtures/signatures/pss-salt20-leaf.der").as_slice(),
            include_bytes!("../../tests/fixtures/signatures/pss-mgf384-leaf.der").as_slice(),
        ] {
            assert_eq!(inspect_certificate_link(unsupported, ca).unwrap().child_signature, CertificateSignature::Unsupported);
        }
        let paths = find_candidate_certificate_paths(leaf, &[], &[ca, other]).unwrap();
        assert_eq!(paths.paths.len(), 2);
        assert_eq!(paths.paths[0].links[0].child_signature, CertificateSignature::Matches);
        assert_eq!(paths.paths[1].links[0].child_signature, CertificateSignature::Differs);
        let mut cert = Certificate::from_der(leaf.as_slice()).unwrap();
        cert.signature_algorithm.parameters = None;
        assert_eq!(inspect_certificate_link(&cert.to_der().unwrap(), ca).unwrap().child_signature, CertificateSignature::Unsupported);
        cert.tbs_certificate.signature.parameters = None;
        assert_eq!(inspect_certificate_link(&cert.to_der().unwrap(), ca).unwrap().child_signature, CertificateSignature::Unsupported);
        let defaults = Any::encode_from(&rsa::pkcs1::RsaPssParams::default()).unwrap();
        cert.signature_algorithm.parameters = Some(defaults.clone());
        cert.tbs_certificate.signature.parameters = Some(defaults);
        assert_eq!(inspect_certificate_link(&cert.to_der().unwrap(), ca).unwrap().child_signature, CertificateSignature::Unsupported);
        let mut restricted = Certificate::from_der(ca.as_slice()).unwrap();
        restricted.tbs_certificate.subject_public_key_info.algorithm.oid = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.10");
        assert_eq!(inspect_certificate_link(leaf, &restricted.to_der().unwrap()).unwrap().child_signature, CertificateSignature::Unsupported);
        assert_eq!(inspect_crl(crl, leaf, ca, 0).unwrap().signature, CertificateSignature::Matches);
        assert_eq!(inspect_crl(crl, leaf, other, 0).unwrap().signature, CertificateSignature::Differs);
        for unsupported in [
            include_bytes!("../../tests/fixtures/signatures/pss-salt20.crl.der").as_slice(),
            include_bytes!("../../tests/fixtures/signatures/pss-mgf384.crl.der").as_slice(),
        ] {
            assert_eq!(inspect_crl(unsupported, leaf, ca, 0).unwrap().signature, CertificateSignature::Unsupported);
        }
        let mut damaged = crl.to_vec();
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        assert_eq!(inspect_crl(&damaged, leaf, ca, 0).unwrap().signature, CertificateSignature::Differs);
        let mut changed = CertificateList::from_der(crl.as_slice()).unwrap();
        changed.signature_algorithm.parameters = None;
        changed.tbs_cert_list.signature.parameters = None;
        assert_eq!(inspect_crl(&changed.to_der().unwrap(), leaf, ca, 0).unwrap().signature, CertificateSignature::Unsupported);
    }

    #[test]
    fn ecdsa_certificate_and_crl_signatures_remain_observations() {
        use x509_cert::{Certificate, crl::CertificateList, der::{Decode, Encode, asn1::Any}};
        let leaf = include_bytes!("../../tests/fixtures/signatures/ec-leaf.der");
        let issuer = include_bytes!("../../tests/fixtures/signatures/ec-ca.der");
        let other = include_bytes!("../../tests/fixtures/signatures/ec-other.der");
        let p384 = include_bytes!("../../tests/fixtures/signatures/ec-p384.der");
        let empty = include_bytes!("../../tests/fixtures/signatures/ec-empty.crl.der");
        let revoked = include_bytes!("../../tests/fixtures/signatures/ec-revoked.crl.der");
        let facts = inspect_certificate_link(leaf, issuer).unwrap();
        assert!(facts.issuer_name_exact);
        assert_eq!(facts.issuer_ca, Some(true));
        assert_eq!(facts.issuer_key_cert_sign, Some(true));
        assert_eq!(facts.child_signature, CertificateSignature::Matches);
        assert_eq!(inspect_certificate_link(leaf, other).unwrap().child_signature, CertificateSignature::Differs);
        assert_eq!(inspect_certificate_link(leaf, p384).unwrap().child_signature, CertificateSignature::Unsupported);
        let candidates = find_candidate_certificate_paths(leaf, &[], &[issuer, other]).unwrap();
        assert_eq!(candidates.paths.len(), 2);
        assert_eq!(candidates.paths[0].links[0].child_signature, CertificateSignature::Matches);
        assert_eq!(candidates.paths[1].links[0].child_signature, CertificateSignature::Differs);
        let mut cert = Certificate::from_der(leaf.as_slice()).unwrap();
        cert.signature_algorithm.parameters = Some(Any::null());
        assert_eq!(inspect_certificate_link(&cert.to_der().unwrap(), issuer).unwrap().child_signature, CertificateSignature::Unsupported);
        cert.tbs_certificate.signature.parameters = Some(Any::null());
        assert_eq!(inspect_certificate_link(&cert.to_der().unwrap(), issuer).unwrap().child_signature, CertificateSignature::Unsupported);
        let facts = inspect_crl(empty, leaf, issuer, 0).unwrap();
        assert_eq!(facts.signature, CertificateSignature::Matches);
        assert_eq!(facts.issuer_crl_sign, Some(true));
        assert!(facts.listed_revocation_time.is_none());
        assert!(inspect_crl(revoked, leaf, issuer, 0).unwrap().listed_revocation_time.is_some());
        assert_eq!(inspect_crl(revoked, leaf, issuer, 0).unwrap().signature, CertificateSignature::Matches);
        assert_eq!(inspect_crl(empty, leaf, other, 0).unwrap().signature, CertificateSignature::Differs);
        assert_eq!(inspect_crl(empty, leaf, p384, 0).unwrap().signature, CertificateSignature::Unsupported);
        let mut damaged = empty.to_vec();
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        assert_eq!(inspect_crl(&damaged, leaf, issuer, 0).unwrap().signature, CertificateSignature::Differs);
        let mut crl = CertificateList::from_der(empty.as_slice()).unwrap();
        crl.signature_algorithm.parameters = Some(Any::null());
        assert_eq!(inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 0).unwrap().signature, CertificateSignature::Unsupported);
        crl.tbs_cert_list.signature.parameters = Some(Any::null());
        assert_eq!(inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 0).unwrap().signature, CertificateSignature::Unsupported);
    }

    #[test]
    fn ecdsa_p384_certificate_and_crl_signatures() {
        use x509_cert::{Certificate, crl::CertificateList, der::{Decode, Encode, asn1::Any}};
        let ca = include_bytes!("../../tests/fixtures/signatures/p384-ca.der");
        let other = include_bytes!("../../tests/fixtures/signatures/p384-other.der");
        let leaf = include_bytes!("../../tests/fixtures/signatures/p384-normal-leaf.der");
        let p256 = include_bytes!("../../tests/fixtures/signatures/ec-ca.der");
        let crl = include_bytes!("../../tests/fixtures/signatures/p384-normal.crl.der");
        let facts = inspect_certificate_link(leaf, ca).unwrap();
        assert!(facts.issuer_name_exact);
        assert_eq!(facts.child_signature, CertificateSignature::Matches);
        assert_eq!(inspect_certificate_link(leaf, other).unwrap().child_signature, CertificateSignature::Differs);
        assert_eq!(inspect_certificate_link(leaf, p256).unwrap().child_signature, CertificateSignature::Unsupported);
        assert_eq!(
            inspect_certificate_link(include_bytes!("../../tests/fixtures/signatures/p384-sha256-leaf.der"), ca).unwrap().child_signature,
            CertificateSignature::Unsupported
        );
        let paths = find_candidate_certificate_paths(leaf, &[], &[ca, other]).unwrap();
        assert_eq!(paths.paths.len(), 2);
        assert_eq!(paths.paths[0].links[0].child_signature, CertificateSignature::Matches);
        assert_eq!(paths.paths[1].links[0].child_signature, CertificateSignature::Differs);
        let mut cert = Certificate::from_der(leaf.as_slice()).unwrap();
        cert.signature_algorithm.parameters = Some(Any::null());
        cert.tbs_certificate.signature.parameters = Some(Any::null());
        assert_eq!(inspect_certificate_link(&cert.to_der().unwrap(), ca).unwrap().child_signature, CertificateSignature::Unsupported);
        assert_eq!(inspect_crl(crl, leaf, ca, 0).unwrap().signature, CertificateSignature::Matches);
        assert_eq!(inspect_crl(crl, leaf, other, 0).unwrap().signature, CertificateSignature::Differs);
        assert_eq!(
            inspect_crl(include_bytes!("../../tests/fixtures/signatures/p384-sha256.crl.der"), leaf, ca, 0).unwrap().signature,
            CertificateSignature::Unsupported
        );
        let mut damaged = crl.to_vec();
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        assert_eq!(inspect_crl(&damaged, leaf, ca, 0).unwrap().signature, CertificateSignature::Differs);
        let mut invalid_crl = CertificateList::from_der(crl.as_slice()).unwrap();
        invalid_crl.signature_algorithm.parameters = Some(Any::null());
        invalid_crl.tbs_cert_list.signature.parameters = Some(Any::null());
        assert_eq!(inspect_crl(&invalid_crl.to_der().unwrap(), leaf, ca, 0).unwrap().signature, CertificateSignature::Unsupported);
    }

    #[test]
    fn crl_observations_keep_absence_separate_from_revocation_status() {
        use x509_cert::{crl::CertificateList, der::{Decode, Encode, asn1::{ObjectIdentifier, OctetString}}, ext::Extension};
        let leaf = include_bytes!("../../tests/fixtures/signatures/crl-leaf.der");
        let issuer = include_bytes!("../../tests/fixtures/signatures/crl-issuer.der");
        let empty = include_bytes!("../../tests/fixtures/signatures/empty.crl.der");
        let revoked = include_bytes!("../../tests/fixtures/signatures/revoked.crl.der");
        let initial = inspect_crl(empty, leaf, issuer, 0).unwrap();
        assert_eq!(initial.time_status, CrlTime::NotYetIssued);
        let facts = inspect_crl(empty, leaf, issuer, initial.this_update).unwrap();
        assert!(facts.issuer_name_exact && facts.certificate_issuer_name_exact);
        assert_eq!(facts.signature, CertificateSignature::Matches);
        assert_eq!(facts.issuer_crl_sign, Some(true));
        assert_eq!(facts.time_status, CrlTime::WithinWindow);
        assert_eq!(facts.scope, CrlScope::NoScopeExtensionsObserved);
        assert_eq!(facts.listed_revocation_time, None);
        let revoked_facts = inspect_crl(revoked, leaf, issuer, initial.this_update).unwrap();
        assert!(revoked_facts.listed_revocation_time.is_some());
        assert_eq!(revoked_facts.signature, CertificateSignature::Matches);
        assert_eq!(inspect_crl(empty, leaf, issuer, initial.next_update.unwrap()).unwrap().time_status, CrlTime::Expired);
        let other = include_bytes!("../../tests/fixtures/signatures/other-issuer.der");
        assert_eq!(inspect_crl(empty, leaf, other, initial.this_update).unwrap().signature, CertificateSignature::Differs);
        let mut modified = empty.to_vec();
        let last = modified.len() - 1;
        modified[last] ^= 1;
        assert_eq!(inspect_crl(&modified, leaf, issuer, initial.this_update).unwrap().signature, CertificateSignature::Differs);
        let mut scoped = CertificateList::from_der(empty.as_slice()).unwrap();
        scoped.tbs_cert_list.crl_extensions.get_or_insert_with(Vec::new).push(Extension {
            extn_id: ObjectIdentifier::new_unwrap("2.5.29.28"),
            critical: true,
            extn_value: OctetString::new(vec![0x30, 0]).unwrap(),
        });
        assert_eq!(inspect_crl(&scoped.to_der().unwrap(), leaf, issuer, initial.this_update).unwrap().scope, CrlScope::UnsupportedExtensions);
    }

    #[test]
    fn crl_number_observations_do_not_decide_revocation() {
        use x509_cert::{crl::CertificateList, der::{Decode, Encode, asn1::{ObjectIdentifier, OctetString}}, ext::Extension};
        let issuer = include_bytes!("../../tests/fixtures/signatures/crl-issuer.der");
        let leaf = include_bytes!("../../tests/fixtures/signatures/crl-leaf.der");
        let empty = include_bytes!("../../tests/fixtures/signatures/empty.crl.der");
        let time = inspect_crl(empty, leaf, issuer, 0).unwrap().this_update;

        let base = inspect_crl(empty, leaf, issuer, time).unwrap();
        assert_eq!(base.crl_number, CrlNumberObservation::NonCritical);
        assert_eq!(base.signature, CertificateSignature::Matches);
        assert_eq!(base.listed_revocation_time, None);

        let mut missing = CertificateList::from_der(empty.as_slice()).unwrap();
        missing.tbs_cert_list.crl_extensions = None;
        let missing_facts = inspect_crl(&missing.to_der().unwrap(), leaf, issuer, time).unwrap();
        assert_eq!(missing_facts.crl_number, CrlNumberObservation::Missing);
        assert_eq!(missing_facts.signature, CertificateSignature::Differs);

        let mut crl = CertificateList::from_der(empty.as_slice()).unwrap();
        crl.tbs_cert_list.crl_extensions.as_mut().unwrap()[0].critical = true;
        let critical = inspect_crl(&crl.to_der().unwrap(), leaf, issuer, time).unwrap();
        assert_eq!(critical.crl_number, CrlNumberObservation::Critical);
        assert_eq!(critical.scope, CrlScope::UnsupportedExtensions);
        assert_eq!(critical.listed_revocation_time, None);

        crl.tbs_cert_list.crl_extensions.as_mut().unwrap()[0].critical = false;
        crl.tbs_cert_list.crl_extensions.as_mut().unwrap()[0].extn_value = OctetString::new([0x02, 0x01, 0xff]).unwrap();
        let malformed = inspect_crl(&crl.to_der().unwrap(), leaf, issuer, time).unwrap();
        assert_eq!(malformed.crl_number, CrlNumberObservation::MalformedNonCritical);
        assert_eq!(malformed.signature, CertificateSignature::Differs);

        crl.tbs_cert_list.crl_extensions.as_mut().unwrap()[0].critical = true;
        assert_eq!(inspect_crl(&crl.to_der().unwrap(), leaf, issuer, time).unwrap().crl_number, CrlNumberObservation::MalformedCritical);

        let dup = crl.tbs_cert_list.crl_extensions.as_ref().unwrap()[0].clone();
        crl.tbs_cert_list.crl_extensions.as_mut().unwrap().push(dup);
        assert!(inspect_crl(&crl.to_der().unwrap(), leaf, issuer, time).is_err());

        let mut unrelated_dup = CertificateList::from_der(empty.as_slice()).unwrap();
        let exts = unrelated_dup.tbs_cert_list.crl_extensions.get_or_insert_with(Vec::new);
        let unrelated = Extension {
            extn_id: ObjectIdentifier::new_unwrap("1.2.3.4"),
            critical: false,
            extn_value: OctetString::new([0x05, 0x00]).unwrap(),
        };
        exts.push(unrelated.clone());
        exts.push(unrelated);
        assert!(inspect_crl(&unrelated_dup.to_der().unwrap(), leaf, issuer, time).is_err());
    }

    #[test]
    fn crl_authority_key_identifiers_are_only_literal_observations() {
        use x509_cert::{Certificate, crl::CertificateList, der::{Decode, Encode, asn1::OctetString}};
        let issuer = include_bytes!("../../tests/fixtures/signatures/aki-issuer.der");
        let leaf = include_bytes!("../../tests/fixtures/signatures/crl-leaf.der");
        let matching = include_bytes!("../../tests/fixtures/signatures/aki-match.crl.der");
        let different = include_bytes!("../../tests/fixtures/signatures/aki-mismatch.crl.der");
        for (crl, comparison) in [
            (matching.as_slice(), KeyIdentifierComparison::Matches),
            (different.as_slice(), KeyIdentifierComparison::Differs),
        ] {
            let facts = inspect_crl(crl, leaf, issuer, 1796083200).unwrap();
            assert_eq!(facts.signature, CertificateSignature::Matches);
            assert_eq!(facts.authority_key.crl_extension, IdentifierExtensionObservation::NonCritical);
            assert_eq!(facts.authority_key.issuer_subject_key_extension, IdentifierExtensionObservation::NonCritical);
            assert_eq!(facts.authority_key.key_identifiers, comparison);
            assert_eq!(facts.authority_key.authority_certificate_issuer_present, Some(false));
            assert_eq!(facts.authority_key.authority_certificate_serial_present, Some(false));
        }
        let mut crl = CertificateList::from_der(matching.as_slice()).unwrap();
        let extensions = crl.tbs_cert_list.crl_extensions.as_mut().unwrap();
        let index = extensions.iter().position(|e| e.extn_id.to_string() == "2.5.29.35").unwrap();
        extensions[index].critical = true;
        let facts = inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200).unwrap();
        assert_eq!(facts.authority_key.crl_extension, IdentifierExtensionObservation::Critical);
        assert_eq!(facts.authority_key.key_identifiers, KeyIdentifierComparison::Matches);
        assert_eq!(facts.scope, CrlScope::UnsupportedExtensions);
        crl.tbs_cert_list.crl_extensions.as_mut().unwrap()[index].critical = false;
        crl.tbs_cert_list.crl_extensions.as_mut().unwrap()[index].extn_value = OctetString::new([0x30, 0x00]).unwrap();
        assert_eq!(
            inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200).unwrap().authority_key.key_identifiers,
            KeyIdentifierComparison::NotComparable
        );
        let extensions = crl.tbs_cert_list.crl_extensions.as_mut().unwrap();
        extensions[index].extn_value = OctetString::new([0x30, 0x02, 0x80, 0x00]).unwrap();
        assert_eq!(
            inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200).unwrap().authority_key.key_identifiers,
            KeyIdentifierComparison::EmptyIdentifier
        );
        crl.tbs_cert_list.crl_extensions.as_mut().unwrap()[index].extn_value = OctetString::new([0xff]).unwrap();
        let facts = inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200).unwrap();
        assert_eq!(facts.authority_key.crl_extension, IdentifierExtensionObservation::MalformedNonCritical);
        assert_eq!(facts.authority_key.key_identifiers, KeyIdentifierComparison::NotComparable);
        crl.tbs_cert_list.crl_extensions.as_mut().unwrap()[index].critical = true;
        assert_eq!(
            inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200).unwrap().authority_key.crl_extension,
            IdentifierExtensionObservation::MalformedCritical
        );
        crl.tbs_cert_list.crl_extensions.as_mut().unwrap().remove(index);
        assert_eq!(
            inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200).unwrap().authority_key.crl_extension,
            IdentifierExtensionObservation::Missing
        );

        let mut cert = Certificate::from_der(issuer.as_slice()).unwrap();
        let exts = cert.tbs_certificate.extensions.as_mut().unwrap();
        let index = exts.iter().position(|e| e.extn_id.to_string() == "2.5.29.14").unwrap();
        exts[index].extn_value = OctetString::new([0xff]).unwrap();
        let facts = inspect_crl(matching, leaf, &cert.to_der().unwrap(), 1796083200).unwrap();
        assert_eq!(facts.authority_key.issuer_subject_key_extension, IdentifierExtensionObservation::MalformedNonCritical);
        assert_eq!(facts.authority_key.key_identifiers, KeyIdentifierComparison::NotComparable);
        cert.tbs_certificate.extensions.as_mut().unwrap()[index].critical = true;
        assert_eq!(
            inspect_crl(matching, leaf, &cert.to_der().unwrap(), 1796083200).unwrap().authority_key.issuer_subject_key_extension,
            IdentifierExtensionObservation::MalformedCritical
        );
        let duplicate = cert.tbs_certificate.extensions.as_ref().unwrap()[index].clone();
        cert.tbs_certificate.extensions.as_mut().unwrap().push(duplicate);
        assert!(inspect_crl(matching, leaf, &cert.to_der().unwrap(), 1796083200).is_err());
        cert.tbs_certificate.extensions.as_mut().unwrap().pop();
        cert.tbs_certificate.extensions.as_mut().unwrap().remove(index);
        assert_eq!(
            inspect_crl(matching, leaf, &cert.to_der().unwrap(), 1796083200).unwrap().authority_key.issuer_subject_key_extension,
            IdentifierExtensionObservation::Missing
        );
    }

    #[test]
    fn crl_scope_claims_remain_unsupported() {
        use x509_cert::{crl::CertificateList, der::{Decode, Encode, asn1::OctetString}};
        let issuer = include_bytes!("../../tests/fixtures/signatures/scope-issuer.der");
        let leaf = include_bytes!("../../tests/fixtures/signatures/crl-leaf.der");
        let encoded = include_bytes!("../../tests/fixtures/signatures/scope-delta.crl.der");
        let facts = inspect_crl(encoded, leaf, issuer, 1796083200).unwrap();
        assert_eq!(facts.signature, CertificateSignature::Matches);
        assert_eq!(facts.scope, CrlScope::UnsupportedExtensions);
        assert_eq!(facts.scope_extensions.delta_indicator, CrlExtensionObservation::Decoded { critical: true, value: () });
        assert_eq!(
            facts.scope_extensions.issuing_distribution_point,
            CrlExtensionObservation::Decoded {
                critical: true,
                value: IssuingDistributionPointClaims {
                    distribution_point_present: true,
                    only_user_certificates: true,
                    only_ca_certificates: false,
                    reasons_present: true,
                    indirect_crl: true,
                    only_attribute_certificates: false,
                },
            }
        );
        assert_eq!(facts.listed_revocation_time, None);

        let mut crl = CertificateList::from_der(encoded.as_slice()).unwrap();
        let exts = crl.tbs_cert_list.crl_extensions.as_mut().unwrap();
        let delta = exts.iter().position(|e| e.extn_id.to_string() == "2.5.29.27").unwrap();
        let idp = exts.iter().position(|e| e.extn_id.to_string() == "2.5.29.28").unwrap();
        exts[delta].critical = false;
        exts[idp].critical = false;
        let modified = crl.to_der().unwrap();
        let facts = inspect_crl(&modified, leaf, issuer, 1796083200).unwrap();
        assert_eq!(facts.scope, CrlScope::UnsupportedExtensions);
        assert_eq!(facts.scope_extensions.delta_indicator, CrlExtensionObservation::Decoded { critical: false, value: () });
        assert!(matches!(facts.scope_extensions.issuing_distribution_point, CrlExtensionObservation::Decoded { critical: false, .. }));
        let exts = crl.tbs_cert_list.crl_extensions.as_mut().unwrap();
        exts[delta].extn_value = OctetString::new([0x02, 0x01, 0xff]).unwrap();
        exts[idp].extn_value = OctetString::new([0xff]).unwrap();
        let facts = inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200).unwrap();
        assert_eq!(facts.scope_extensions.delta_indicator, CrlExtensionObservation::Malformed { critical: false });
        assert_eq!(facts.scope_extensions.issuing_distribution_point, CrlExtensionObservation::Malformed { critical: false });
        assert_eq!(facts.scope, CrlScope::UnsupportedExtensions);
        let exts = crl.tbs_cert_list.crl_extensions.as_mut().unwrap();
        let duplicate = exts[idp].clone();
        exts.push(duplicate);
        assert!(inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200).is_err());
        let empty = include_bytes!("../../tests/fixtures/signatures/empty.crl.der");
        let issuer = include_bytes!("../../tests/fixtures/signatures/crl-issuer.der");
        let facts = inspect_crl(empty, leaf, issuer, 1796083200).unwrap();
        assert_eq!(facts.scope_extensions.delta_indicator, CrlExtensionObservation::Absent);
        assert_eq!(facts.scope_extensions.issuing_distribution_point, CrlExtensionObservation::Absent);
    }

    #[test]
    fn matched_crl_entry_extensions_are_claims_not_status() {
        use x509_cert::{crl::CertificateList, der::{Decode, Encode, asn1::{ObjectIdentifier, OctetString}}, ext::Extension};
        let issuer = include_bytes!("../../tests/fixtures/signatures/entry-issuer.der");
        let leaf = include_bytes!("../../tests/fixtures/signatures/entry-leaf.der");
        let bytes = include_bytes!("../../tests/fixtures/signatures/entry-remove.crl.der");
        let facts = inspect_crl(bytes, leaf, issuer, 1796083200).unwrap();
        assert_eq!(facts.signature, CertificateSignature::Matches);
        assert_eq!(facts.scope, CrlScope::UnsupportedExtensions);
        assert!(facts.listed_revocation_time.is_some());
        let claims = facts.listed_entry_extensions.unwrap();
        assert_eq!(claims.reason, CrlExtensionObservation::Decoded { critical: false, value: 8 });
        assert_eq!(claims.invalidity_date, CrlExtensionObservation::Decoded { critical: false, value: 1777593600 });
        assert!(!claims.certificate_issuer_present);
        assert_eq!(claims.other_extensions, 0);
        let other = include_bytes!("../../tests/fixtures/signatures/crl-leaf.der");
        let facts = inspect_crl(bytes, other, issuer, 1796083200).unwrap();
        assert_eq!(facts.listed_revocation_time, None);
        assert_eq!(facts.listed_entry_extensions, None);

        let mut crl = CertificateList::from_der(bytes.as_slice()).unwrap();
        let exts = crl.tbs_cert_list.revoked_certificates.as_mut().unwrap()[0].crl_entry_extensions.as_mut().unwrap();
        let reason = exts.iter().position(|e| e.extn_id.to_string() == "2.5.29.21").unwrap();
        let invalidity = exts.iter().position(|e| e.extn_id.to_string() == "2.5.29.24").unwrap();
        exts[reason].extn_value = OctetString::new([0x0a, 0x01, 0x07]).unwrap();
        exts[reason].critical = true;
        exts[invalidity].extn_value = OctetString::new([0xff]).unwrap();
        exts.push(Extension {
            extn_id: ObjectIdentifier::new_unwrap("2.5.29.29"),
            critical: true,
            extn_value: OctetString::new([0xff]).unwrap(),
        });
        exts.push(Extension {
            extn_id: ObjectIdentifier::new_unwrap("1.2.3.4"),
            critical: false,
            extn_value: OctetString::new([0xff]).unwrap(),
        });
        let facts = inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200).unwrap();
        let claims = facts.listed_entry_extensions.unwrap();
        assert_eq!(claims.reason, CrlExtensionObservation::Malformed { critical: true });
        assert_eq!(claims.invalidity_date, CrlExtensionObservation::Malformed { critical: false });
        assert!(claims.certificate_issuer_present);
        assert_eq!(claims.other_extensions, 1);
        let exts = crl.tbs_cert_list.revoked_certificates.as_mut().unwrap()[0].crl_entry_extensions.as_mut().unwrap();
        exts.push(exts[reason].clone());
        assert!(inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200).is_err());
        crl.tbs_cert_list.revoked_certificates.as_mut().unwrap()[0].crl_entry_extensions = None;
        let claims = inspect_crl(&crl.to_der().unwrap(), leaf, issuer, 1796083200)
            .unwrap()
            .listed_entry_extensions
            .unwrap();
        assert_eq!(claims.reason, CrlExtensionObservation::Absent);
        assert_eq!(claims.invalidity_date, CrlExtensionObservation::Absent);
    }
}
