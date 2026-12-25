// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Looking at the digital signatures of an OPC package (`.docx`, `.xlsx`, `.pptx`): ECMA-376 Part 2, "Digital Signatures"
//! (XML-DSig, W3C xmldsig-core, with the package's own reference rules).
//!
//! What it tells: whether the package has signatures (the `digital-signature/origin` relationship, the signature parts under it),
//! and for each signature whether its structure is well formed, whether the digest of each thing it covers (the parts it lists, in
//! its Manifest) is what the signature says, and whether the signature value is a valid signature of `SignedInfo` by the key of the
//! certificate the signature carries.
//!
//! What it tells of the signature's reach (GitHub issue #232, `tasks/doc/test-design/issue-232-signature-range.md`): the parts of the package the signature does not list (what Office
//! lists is every part but the document properties `docProps/`, `[Content_Types].xml`, the signature's own parts and the entries of the file that are not parts, such as Word's
//! `[trash]/`: measured on Office's own signatures of the three formats), and the parts whose content type is not the one the signature was made with (`?ContentType=` of the reference).
//! The parts the signature does not list and the changed content types are reported beside the checks and do not change [`Status`]: Office says "valid" of a file with a part more, a reordered ZIP and (Word and Excel) a
//! changed content type (Office 365 COM, `Signature.IsValid` of Word, Excel and PowerPoint files signed and then changed, 2026-11-30, T-O2, T-O7, T-O8; PowerPoint says invalid of the changed content type, not explained).
//! A relationship added to a signed relationships part (not the package's root) makes Office say "invalid" in all three (T-O3), so it is a [`Status::Mismatch`] here.
//!
//! What it does not tell: whether the certificate can be trusted (it hands the certificates to the caller; the operating system judges the chain), whether
//! there is a time stamp, whether the relationships a signature does not list were added after it, and so whether the signature is "valid" in the sense of a signing law. A result of [`Status::Consistent`] means only that the
//! numbers in the signature agree with the file. Nothing is fetched: a reference to anything outside the package is reported as
//! not inspectable.

pub(crate) mod c14n;
pub mod ocsp;
pub mod pki;
pub mod timestamp;
pub mod x509;
pub mod xades;

pub use timestamp::TimestampReport;
pub use x509::{ParsedCrl, parse_crl};

use std::collections::{HashMap, HashSet};

use crate::package::{Package, relationships_part, resolve};
use crate::xml::{Document, NodeId, NodeKind};

pub const ORIGIN_RELATIONSHIP: &str = "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/origin";
pub const SIGNATURE_RELATIONSHIP: &str = "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/signature";
pub(crate) const NS_DSIG: &str = "http://www.w3.org/2000/09/xmldsig#";
const RELATIONSHIP_TRANSFORM: &str = "http://schemas.openxmlformats.org/package/2006/RelationshipTransform";
const RELATIONSHIP_TRANSFORM_2005: &str = "http://schemas.openxmlformats.org/package/2005/06/RelationshipTransform";
const OPC_DS: &str = "http://schemas.openxmlformats.org/package/2006/digital-signature";
const RELATIONSHIPS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const SIGNATURE_DIRECTORY: &str = "_xmlsignatures/";
const MAX_SIGNATURE_XML_BYTES: usize = 8 * 1024 * 1024;
const MAX_ADDITIONAL_OBJECT_BYTES: usize = 16 * 1024 * 1024;
const MAX_REFERENCES: usize = 256;
const MAX_URI_BYTES: usize = 4096;

/// Strictly decode non-empty canonical RFC 4648 base64 after stripping XML whitespace.
pub(crate) fn decode_strict_base64(text: &str) -> Option<Vec<u8>> {
    let encoded: String = text
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r' | ' '))
        .collect();
    crate::base64::decode(&encoded).filter(|v| !v.is_empty() && crate::base64::encode(v) == encoded)
}

/// What a package's signatures are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inspection {
    /// No signature.
    Unsigned,
    /// The package says it has signatures but the way they are kept is broken.
    Malformed(Malformed),
    /// One report per signature part.
    Signed(Vec<SignatureReport>),
}

/// How a signature's (or the package's) structure is broken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Malformed {
    /// The relationships of the package or of the origin part cannot be read.
    Relationships,
    /// Signature parts are there but nothing in the package points to them.
    OriginMissing,
    /// The origin relationship points at a part that is not in the file.
    OriginPartMissing,
    /// A signature relationship points at a part that is not in the file.
    SignaturePartMissing,
    /// The signature part cannot be read.
    Unreadable,
    /// The signature part is not well-formed XML.
    Xml,
    /// The root is not an XML-DSig `Signature`.
    NotSignature,
    NoSignedInfo,
    NoSignatureValue,
    /// `SignedInfo` has no `Reference` (or has too many / duplicate XML IDs).
    NoReference,
    /// A `Reference` without its `DigestMethod` or `DigestValue`, or an ambiguous ID/binding.
    BadReference,
    /// A `DigestValue` or the `SignatureValue` is not valid base64.
    BadBase64,
}

impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Malformed::Relationships => "malformed digital signature relationships",
            Malformed::OriginMissing => "digital signature parts present without an origin relationship",
            Malformed::OriginPartMissing => "digital signature origin part is missing",
            Malformed::SignaturePartMissing => "digital signature part is missing",
            Malformed::Unreadable => "signature part is unreadable or too large",
            Malformed::Xml => "signature part is not well-formed XML",
            Malformed::NotSignature => "signature root element is not XML-DSig Signature",
            Malformed::NoSignedInfo => "signature has missing or duplicate SignedInfo",
            Malformed::NoSignatureValue => "signature has missing or duplicate SignatureValue",
            Malformed::NoReference => "SignedInfo has no Reference",
            Malformed::BadReference => "malformed Reference or ambiguous signature identifier",
            Malformed::BadBase64 => "invalid base64 encoding in signature",
        })
    }
}

/// The result of one comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// The value computed from the file is what the signature says.
    Match,
    /// It is not.
    Mismatch,
    /// A part the signature covers is not in the file.
    PartMissing,
    /// An algorithm, transform or key type this does not handle (its identifier).
    Unsupported(String),
    /// It could not be done.
    Uninspectable(Reason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The reference points outside the package (a URL); it is not fetched.
    External,
    /// The signature carries no certificate or key.
    NoKey,
    /// The certificate cannot be read.
    BadKey,
    /// A same-document reference (`#id`) names nothing.
    TargetMissing,
    /// A transform needs XML and the part is not.
    NotXml,
    /// A time-stamp token cannot be parsed.
    BadToken,
}

/// The overall result of one signature, the most serious of its checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// The signature value and every digest agree with the file (and nothing more is known: see the module).
    Consistent,
    /// Something could not be checked.
    Uninspectable,
    /// Something is not handled.
    Unsupported,
    /// A digest or the signature value does not agree with the file, or a covered part is gone.
    Mismatch,
    /// The signature's structure is broken.
    Malformed,
}

/// The signature algorithm declared and checked for `<SignatureValue>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignatureAlgorithm {
    RsaSha1 { key_bits: usize },
    RsaSha256,
    RsaSha384,
    RsaSha512,
    RsaPssSha256,
    EcdsaP256,
    EcdsaP384,
    Other(String),
}

/// The digest algorithm declared for a `<Reference>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DigestAlgorithm {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
    Other(String),
}

/// Comparison between a Manifest reference's `?ContentType=` query parameter and `[Content_Types].xml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentTypeCheck {
    Matches,
    Differs,
    Missing,
    Unsupported,
}

/// How a Manifest reference to a `.rels` part selects relationships.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelationshipReference {
    /// The reference declares the complete relationship part as raw bytes.
    WholePart,
    Filtered(RelationshipSelection),
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipSelection {
    pub selected: usize,
    pub unselected: usize,
    pub unmatched_id_selectors: usize,
    pub unmatched_type_selectors: usize,
    /// Up to eight examples each, truncated at 200 characters.
    pub selected_examples: Vec<String>,
    pub unselected_examples: Vec<String>,
    pub examples_truncated: bool,
}

/// Literal current package-entry inventory relative to one manifest. This does not
/// establish coverage: transformations, relationships, other references,
/// signatures and OPC metadata require separate interpretation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestInventory {
    pub entries: usize,
    pub unlisted: usize,
    pub ambiguous_entries: usize,
    pub unresolved_references: usize,
    /// At most 16 examples; names longer than 200 characters are shortened.
    pub unlisted_examples: Vec<String>,
    pub examples_truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceReport {
    /// The URI as written (for a part, `/word/document.xml?ContentType=…`).
    pub uri: String,
    /// Whether the `<Reference>` carried a `URI` attribute.
    pub uri_present: bool,
    /// Listed in the signature's Manifest (what the package's parts are) rather than directly in `SignedInfo`.
    pub in_manifest: bool,
    /// Whether this `SignedInfo` reference targets the package `<Object>` containing the Manifest.
    pub is_package_object: bool,
    /// Value of `Reference/@Type`, if present.
    pub reference_type: Option<String>,
    /// Digest algorithm declared by `DigestMethod/@Algorithm`, if present.
    pub digest_algorithm: Option<DigestAlgorithm>,
    pub check: Check,
    /// For a Manifest reference, comparison of `?ContentType=` against `[Content_Types].xml`.
    pub content_type: Option<ContentTypeCheck>,
    /// For a relationships part signed through the relationship transform: which relationships it lists (`mdssi:RelationshipReference/@SourceId`, `RelationshipsGroupReference/@SourceType`).
    /// `None` when the reference does not select relationships (the whole part is signed).
    pub selected_relationships: Option<SelectedRelationships>,
    /// Detailed relationship-transform selection statistics for `.rels` Manifest references.
    pub relationship_reference: Option<RelationshipReference>,
    /// Unauthenticated XAdES `SigningCertificateV2` / `IssuerSerialV2` observations for `SignedProperties` references.
    pub xades: Option<xades::XadesObservations>,
}

/// The relationships a relationship transform selects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectedRelationships {
    pub ids: Vec<String>,
    pub types: Vec<String>,
}

/// A signed part whose content type is no longer the one the signature's reference gives (`?ContentType=`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentTypeChange {
    /// The part's name as the package has it.
    pub part: String,
    /// The type the reference was made with.
    pub signed: String,
    /// The type the package gives the part now (`None`: none).
    pub now: Option<String>,
}

/// A relationship of a package that a signature does not list: the signature selects the relationships of a relationships part by their ids (or types) and this one is not among them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnlistedRelationship {
    /// The relationships part it is in.
    pub rels_part: String,
    pub id: String,
    pub kind: String,
    /// As written, and whether it is external (a URL).
    pub target: String,
    pub external: bool,
}

/// What a signature reaches in the package (see the module): the parts it does not list and the parts whose content type changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    /// The parts of the package that a signature of Office would have listed and this one does not (sorted by name). Empty with `unchecked`.
    pub uncovered_parts: Vec<String>,
    /// Signed parts whose content type is not the signed one.
    pub content_type_changes: Vec<ContentTypeChange>,
    /// The relationships of the signed relationships parts that the signature's selection does not include (what Office leaves out of its own selection, the relationships to the document properties and
    /// the signature's origin, is not asked about).
    pub unlisted_relationships: Vec<UnlistedRelationship>,
    /// Two parts of the package have names that differ only in case (not valid in a package): which of them the signature covers cannot be said, so none is reported as uncovered.
    pub unchecked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignatureReport {
    /// The signature part's name.
    pub part: String,
    pub status: Status,
    /// Set when `status` is `Malformed`.
    pub malformed: Option<Malformed>,
    /// The subject name of the certificate, as it is written there (not checked to be anybody).
    pub signer: Option<String>,
    /// The DER of every certificate the signature carries (`X509Certificate`), in the order of the file; the first is the signer's.
    /// Whether they can be trusted is for the operating system to say (see the shell's `signature_trust`); nothing here judges it.
    pub certificates: Vec<Vec<u8>>,
    /// The signing time the signature states (`mdssi:SignatureTime`), as written. Shown only; no check uses it.
    pub signing_time: Option<String>,
    /// The signature value against `SignedInfo` (`None` when malformed).
    pub signature_value: Option<Check>,
    /// Signature algorithm observed in `<SignatureMethod>`.
    pub signature_algorithm: Option<SignatureAlgorithm>,
    pub references: Vec<ReferenceReport>,
    /// What the signature reaches in the package (`None` when the signature is malformed).
    pub scope: Option<Scope>,
    /// Literal inventory of package entries against Manifest URIs (`None` when malformed).
    pub manifest_inventory: Option<ManifestInventory>,
    /// Untrusted `certificatePolicies` extension observations (`None` when single embedded cert cannot be extracted).
    pub certificate_policies: Option<pki::CertificatePolicyObservations>,
    /// Untrusted AIA / CRL location hints (`None` when single embedded cert cannot be extracted).
    pub certificate_locations: Option<pki::CertificateLocationHints>,
    /// XAdES RFC 3161 signature time-stamps (`SignatureTimeStamp`), in the order written.
    pub timestamps: Vec<TimestampReport>,
}

/// Whether a DER X.509 certificate carries the `id-kp-timeStamping` (`1.3.6.1.5.5.7.3.8`) extended key usage.
/// Returns `None` if `der` is not a readable X.509 certificate.
pub fn certificate_has_time_stamping_eku(der: &[u8]) -> Option<bool> {
    x509::parse_certificate(der).map(|c| c.has_time_stamping_eku)
}

/// All URIs listed in a DER X.509 certificate's `cRLDistributionPoints` (`2.5.29.31`) extension.
pub fn certificate_crl_urls(der: &[u8]) -> Vec<String> {
    x509::parse_certificate(der).map_or_default(|c| c.crl_distribution_points)
}

/// Raw DER of `(issuer, subject)` from a DER X.509 certificate (for chain walking and self-signed detection).
pub fn certificate_issuer_and_subject(der: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    x509::parse_certificate(der).map(|c| (c.issuer_der, c.subject_der))
}

/// Leading-zero-stripped serial number of a DER X.509 certificate.
pub fn certificate_serial_number(der: &[u8]) -> Option<Vec<u8>> {
    x509::parse_certificate(der).map(|c| c.serial_number)
}

/// The parts that no signature of the package lists: those every signature's report calls uncovered (sorted). Empty when a signature's reach could not be checked (`Scope::unchecked`, or a malformed signature),
/// since which part it covers cannot be said (GitHub issue #232, R9).
pub fn uncovered_by_every_signature(reports: &[SignatureReport]) -> Vec<String> {
    let mut common: Option<Vec<String>> = None;
    for report in reports {
        let Some(scope) = report.scope.as_ref().filter(|s| !s.unchecked) else {
            return Vec::new();
        };
        common = Some(match common {
            None => scope.uncovered_parts.clone(),
            Some(c) => c
                .into_iter()
                .filter(|p| scope.uncovered_parts.contains(p))
                .collect(),
        });
    }
    common.unwrap_or_default()
}

/// Whether the package has at least one signature part (cheap: the two relationship parts are read).
/// A broken or ambiguous signature structure counts as present so a signed file is never silently overwritten.
pub fn has_signature(package: &Package) -> bool {
    signature_parts(package).map_or(true, |parts| !parts.is_empty())
}

/// Strict package signature discovery for callers that distinguish unsigned, signed, and malformed packages.
pub fn signature_presence(package: &Package) -> Result<bool, Malformed> {
    signature_parts(package).map(|parts| !parts.is_empty())
}

fn relationship_targets(
    package: &Package,
    source: &str,
    wanted: &str,
    missing_target_error: Malformed,
) -> Result<Vec<String>, Malformed> {
    let rels = relationships_part(source);
    if !package.contains(&rels) {
        return Ok(Vec::new());
    }
    let doc = package.xml(&rels).map_err(|_| Malformed::Relationships)?;
    let root = doc.root_element().ok_or(Malformed::Relationships)?;
    if doc.local_name(root) != "Relationships" || doc.namespace(root) != Some(RELATIONSHIPS_NS) {
        return Err(Malformed::Relationships);
    }
    let mut ids = HashSet::new();
    let mut result = Vec::new();
    for node in doc.elements(root) {
        if doc.local_name(node) != "Relationship" || doc.namespace(node) != Some(RELATIONSHIPS_NS) {
            return Err(Malformed::Relationships);
        }
        let id = doc
            .attr(node, "Id")
            .filter(|s| !s.is_empty())
            .ok_or(Malformed::Relationships)?;
        if !ids.insert(id) {
            return Err(Malformed::Relationships);
        }
        let kind = doc.attr(node, "Type").ok_or(Malformed::Relationships)?;
        let target = doc.attr(node, "Target").ok_or(Malformed::Relationships)?;
        if kind != wanted {
            continue;
        }
        if doc.attr(node, "TargetMode").is_some_and(|mode| mode != "Internal")
            || target.is_empty()
            || target.contains(['?', '#', '\\', '%', ':'])
        {
            return Err(Malformed::Relationships);
        }
        let dir = source.rsplit_once('/').map_or("", |(dir, _)| dir);
        let mut parts: Vec<&str> = if target.starts_with('/') || dir.is_empty() {
            Vec::new()
        } else {
            dir.split('/').collect()
        };
        for component in target.trim_start_matches('/').split('/') {
            match component {
                "" => return Err(Malformed::Relationships),
                "." => {}
                ".." => {
                    if parts.pop().is_none() {
                        return Err(Malformed::Relationships);
                    }
                }
                _ => parts.push(component),
            }
        }
        let name = parts.join("/");
        if !package.contains(&name) {
            return Err(missing_target_error.clone());
        }
        if result.contains(&name) {
            return Err(Malformed::Relationships);
        }
        result.push(name);
    }
    Ok(result)
}

/// Locate the package's registered signature parts without asserting validity.
pub fn signature_parts(package: &Package) -> Result<Vec<String>, Malformed> {
    let origins = relationship_targets(package, "", ORIGIN_RELATIONSHIP, Malformed::OriginPartMissing)?;
    if origins.len() > 1 {
        return Err(Malformed::Relationships);
    }
    let Some(origin) = origins.first() else {
        let has_orphan = package.names().any(|n| {
            !n.ends_with('/')
                && n.split('/')
                    .next()
                    .is_some_and(|root| root.eq_ignore_ascii_case("_xmlsignatures"))
        });
        return if has_orphan {
            Err(Malformed::OriginMissing)
        } else {
            Ok(Vec::new())
        };
    };
    let signatures = relationship_targets(package, origin, SIGNATURE_RELATIONSHIP, Malformed::SignaturePartMissing)?;
    if signatures.is_empty() {
        return Err(Malformed::SignaturePartMissing);
    }
    Ok(signatures)
}

/// Take every digital signature out of `package` (what Office does when a signed file is edited and saved): the parts under
/// `_xmlsignatures/`, the origin part and the signature parts the relationships lead to (with their relationship parts), the
/// package's `digital-signature/origin` relationship, and their entries in `[Content_Types].xml` (an `Override` of each part, and
/// the `Default` of an extension no remaining part has). Everything else is untouched. Returns whether there was anything to take out.
pub fn strip(package: &mut Package) -> Result<bool, crate::Error> {
    let mut doomed: Vec<String> = package
        .names()
        .filter(|n| {
            n.split('/')
                .next()
                .is_some_and(|root| root.eq_ignore_ascii_case("_xmlsignatures"))
        })
        .map(str::to_string)
        .collect();
    let root_rels = package.relationships("")?;
    let origins: Vec<_> = root_rels
        .iter()
        .filter(|r| r.kind == ORIGIN_RELATIONSHIP)
        .collect();
    for origin in &origins {
        if origin.external {
            continue;
        }
        let origin_part = resolve("", &origin.target);
        if package.contains(&origin_part) {
            let dir = origin_part.rfind('/').map_or("", |i| &origin_part[..i]);
            for r in package
                .relationships(&origin_part)?
                .iter()
                .filter(|r| r.kind == SIGNATURE_RELATIONSHIP && !r.external)
            {
                doomed.push(resolve(dir, &r.target));
            }
            doomed.push(crate::package::relationships_part(&origin_part));
            doomed.push(origin_part);
        }
    }
    doomed.sort();
    doomed.dedup();
    doomed.retain(|n| package.contains(n));
    if doomed.is_empty() && origins.is_empty() {
        return Ok(false);
    }
    for origin in &origins {
        package.remove_relationship("", &origin.id)?;
    }
    let mut extensions: Vec<String> = Vec::new();
    for name in &doomed {
        package.remove_override(name)?;
        if let Some((_, e)) = name.rsplit_once('.') {
            extensions.push(e.to_ascii_lowercase());
        }
        package.remove(name);
    }
    extensions.sort();
    extensions.dedup();
    for e in extensions {
        // A `Default` only for an extension no part is left with (an `.xml` or `.rels` default stays: the other parts use it).
        if !package
            .names()
            .any(|n| n.rsplit_once('.').is_some_and(|(_, x)| x.eq_ignore_ascii_case(&e)))
        {
            package.remove_default(&e)?;
        }
    }
    Ok(true)
}

/// [`strip`] on a package's bytes: `Ok(None)` when the file is not a package or has no signature (nothing to change).
pub fn strip_bytes(bytes: &[u8]) -> Result<Option<Vec<u8>>, crate::Error> {
    let Ok(mut package) = Package::open(bytes.to_vec()) else {
        return Ok(None);
    };
    if !strip(&mut package)? {
        return Ok(None);
    }
    Ok(Some(package.save(Default::default())?))
}

/// Inspect every signature of `package`.
pub fn inspect(package: &Package) -> Inspection {
    match signature_parts(package) {
        Err(m) => Inspection::Malformed(m),
        Ok(parts) if parts.is_empty() => Inspection::Unsigned,
        Ok(parts) => Inspection::Signed(
            parts
                .into_iter()
                .map(|p| inspect_signature(package, &p))
                .collect(),
        ),
    }
}

/// Inspect one registered signature part of `package`. Unregistered parts return `Err(Malformed::SignaturePartMissing)`.
pub fn inspect_part(package: &Package, part: &str) -> Result<SignatureReport, Malformed> {
    if !signature_parts(package)?.iter().any(|p| p == part) {
        return Err(Malformed::SignaturePartMissing);
    }
    Ok(inspect_signature(package, part))
}

pub(crate) fn check_status(check: &Check) -> Status {
    match check {
        Check::Match => Status::Consistent,
        Check::Uninspectable(_) => Status::Uninspectable,
        Check::Unsupported(_) => Status::Unsupported,
        Check::Mismatch | Check::PartMissing => Status::Mismatch,
    }
}

fn inspect_signature(package: &Package, part: &str) -> SignatureReport {
    match analyse(package, part) {
        Err(m) => SignatureReport {
            part: part.to_string(),
            status: Status::Malformed,
            malformed: Some(m),
            signer: None,
            certificates: Vec::new(),
            signing_time: None,
            signature_value: None,
            signature_algorithm: None,
            references: Vec::new(),
            scope: None,
            manifest_inventory: None,
            certificate_policies: None,
            certificate_locations: None,
            timestamps: Vec::new(),
        },
        Ok((
            signer,
            signature_algorithm,
            value,
            references,
            certificates,
            signing_time,
            certificate_policies,
            certificate_locations,
            timestamps,
        )) => {
            let mut status = Status::Consistent;
            for check in std::iter::once(&value).chain(references.iter().map(|r| &r.check)) {
                status = status.max(check_status(check));
            }
            let scope = scope_of(package, &references);
            // Office's own judgment (T-O3): a relationship added to a signed relationships part, which the signature's selection does not list, is invalid, though the digests agree.
            // PowerPoint, unlike Word and Excel, compares the content type a reference was signed with (T-O7: the content type of the theme changed: invalid in PowerPoint, valid in the other two).
            if scope
                .content_type_changes
                .iter()
                .any(|c| c.part.trim_start_matches('/').starts_with("ppt/"))
            {
                status = status.max(Status::Mismatch);
            }
            if scope
                .unlisted_relationships
                .iter()
                .any(|r| r.rels_part != "_rels/.rels")
            {
                status = status.max(Status::Mismatch);
            }
            let manifest_inventory = Some(inspect_manifest_inventory(package, &references));
            SignatureReport {
                part: part.to_string(),
                status,
                malformed: None,
                signer,
                certificates,
                signing_time,
                signature_value: Some(value),
                signature_algorithm,
                references,
                scope: Some(scope),
                manifest_inventory,
                certificate_policies,
                certificate_locations,
                timestamps,
            }
        }
    }
}

/// The name of a part as OPC compares it: without the leading `/`, in lower case.
fn part_key(name: &str) -> String {
    name.trim_start_matches('/').to_lowercase()
}

/// The `ContentType` a reference's URI says (`/word/document.xml?ContentType=application/…`), percent-decoded.
fn signed_content_type(uri: &str) -> Option<String> {
    let query = uri.split_once('?')?.1.split('#').next()?;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("ContentType="))
        .map(percent_decode)
}

/// The names (as [`part_key`]) of the package's signature parts: the origin part, the signature parts, their relationship parts, and everything under `_xmlsignatures/`.
fn signature_part_keys(package: &Package) -> HashSet<String> {
    let mut keys: HashSet<String> = package
        .names()
        .filter(|n| {
            n.split('/')
                .next()
                .is_some_and(|root| root.eq_ignore_ascii_case("_xmlsignatures"))
                || n.starts_with(SIGNATURE_DIRECTORY)
        })
        .map(part_key)
        .collect();
    if let Ok(rels) = package.relationships("") {
        for origin in rels
            .iter()
            .filter(|r| r.kind == ORIGIN_RELATIONSHIP && !r.external)
        {
            let origin_part = resolve("", &origin.target);
            keys.insert(part_key(&origin_part));
            keys.insert(part_key(&relationships_part(&origin_part)));
            let dir = origin_part.rfind('/').map_or("", |i| &origin_part[..i]);
            if let Ok(inner) = package.relationships(&origin_part) {
                for r in inner
                    .iter()
                    .filter(|r| r.kind == SIGNATURE_RELATIONSHIP && !r.external)
                {
                    let signature = resolve(dir, &r.target);
                    keys.insert(part_key(&relationships_part(&signature)));
                    keys.insert(part_key(&signature));
                }
            }
        }
    }
    keys
}

/// The reach of a signature whose references are `references`: the parts it lists against the package's, and the content types it was made with against the package's now.
fn scope_of(package: &Package, references: &[ReferenceReport]) -> Scope {
    let names: Vec<&str> = package.names().collect();
    // Two names that differ only in case: not a package; nothing is said of what is covered.
    let mut seen = HashSet::new();
    if names
        .iter()
        .filter(|n| !n.ends_with('/'))
        .any(|n| !seen.insert(part_key(n)))
    {
        return Scope {
            unchecked: true,
            ..Scope::default()
        };
    }
    let actual: HashMap<String, &str> = names.iter().map(|n| (part_key(n), *n)).collect();
    let mut covered = HashSet::new();
    let mut content_type_changes = Vec::new();
    for r in references.iter().filter(|r| r.in_manifest) {
        if r.uri.starts_with('#') || has_scheme(&r.uri) {
            continue;
        }
        let key = part_key(&part_name(&r.uri));
        covered.insert(key.clone());
        if let (Some(signed), Some(name)) = (signed_content_type(&r.uri), actual.get(&key)) {
            let now = package.content_type(name).ok().flatten();
            if now.as_deref().is_none_or(|n| !n.eq_ignore_ascii_case(&signed)) {
                content_type_changes.push(ContentTypeChange {
                    part: name.to_string(),
                    signed,
                    now,
                });
            }
        }
    }
    let signature_parts = signature_part_keys(package);
    let mut unlisted_relationships = Vec::new();
    for r in references.iter().filter(|r| r.in_manifest) {
        let (Some(selected), false, false) = (
            &r.selected_relationships,
            r.uri.starts_with('#'),
            has_scheme(&r.uri),
        ) else {
            continue;
        };
        let Some(rels_part) = actual.get(&part_key(&part_name(&r.uri))) else {
            continue;
        };
        let source = if *rels_part == "_rels/.rels" {
            Some(String::new())
        } else {
            rels_part.rsplit_once("/_rels/").and_then(|(dir, file)| {
                file.strip_suffix(".rels").map(|f| {
                    if dir.is_empty() {
                        f.to_string()
                    } else {
                        format!("{dir}/{f}")
                    }
                })
            })
        };
        let Some(source) = source else { continue };
        let Ok(rels) = package.relationships(&source) else {
            continue;
        };
        for rel in rels {
            if selected.ids.contains(&rel.id)
                || selected.types.contains(&rel.kind)
                || rel.kind == ORIGIN_RELATIONSHIP
            {
                continue;
            }
            // The relationships to the document properties are not in Office's selection either.
            if !rel.external
                && part_key(&resolve(
                    source.rfind('/').map_or("", |i| &source[..i]),
                    &rel.target,
                ))
                .starts_with("docprops/")
            {
                continue;
            }
            unlisted_relationships.push(UnlistedRelationship {
                rels_part: rels_part.to_string(),
                id: rel.id,
                kind: rel.kind,
                target: rel.target,
                external: rel.external,
            });
        }
    }
    unlisted_relationships.sort_by(|a, b| (&a.rels_part, &a.id).cmp(&(&b.rels_part, &b.id)));
    let mut uncovered_parts: Vec<String> = names
        .iter()
        .filter(|n| {
            let key = part_key(n);
            // Not a part (a folder entry, Word's `[trash]/`), the content types, the signature's own, the document properties (Office does not list them): not expected to be listed.
            !n.ends_with('/')
                && !n.starts_with('[')
                && !key.starts_with("docprops/")
                && !signature_parts.contains(&key)
                && !covered.contains(&key)
        })
        .map(|n| n.to_string())
        .collect();
    uncovered_parts.sort();
    content_type_changes.sort_by(|a, b| a.part.cmp(&b.part));
    Scope {
        uncovered_parts,
        content_type_changes,
        unlisted_relationships,
        unchecked: false,
    }
}

/// Literal current package-entry inventory relative to one manifest.
fn inspect_manifest_inventory(package: &Package, references: &[ReferenceReport]) -> ManifestInventory {
    fn simple_path(path: &str) -> bool {
        !path.is_empty()
            && !path.starts_with('/')
            && !path.contains(['%', '\\', '#', ':', '?'])
            && !path
                .split('/')
                .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    }
    let mut paths = HashSet::new();
    let mut unresolved_references = 0usize;
    for reference in references.iter().filter(|r| r.in_manifest) {
        let parsed = reference
            .uri
            .strip_prefix('/')
            .and_then(|uri| uri.split_once("?ContentType="));
        match parsed {
            Some((path, content_type))
                if simple_path(path)
                    && !content_type.is_empty()
                    && !content_type.contains(['%', '&', '#', '?']) =>
            {
                paths.insert(path);
            }
            _ => unresolved_references += 1,
        }
    }
    let mut inventory = ManifestInventory {
        entries: 0,
        unlisted: 0,
        ambiguous_entries: 0,
        unresolved_references,
        unlisted_examples: Vec::new(),
        examples_truncated: false,
    };
    for name in package.names().filter(|name| !name.ends_with('/')) {
        inventory.entries += 1;
        if !simple_path(name) {
            inventory.ambiguous_entries += 1;
            continue;
        }
        if !paths.contains(name) {
            inventory.unlisted += 1;
            if inventory.unlisted_examples.len() < 16 {
                let mut chars = name.chars();
                let mut example: String = chars.by_ref().take(200).collect();
                if chars.next().is_some() {
                    example.push('…');
                    inventory.examples_truncated = true;
                }
                inventory.unlisted_examples.push(example);
            } else {
                inventory.examples_truncated = true;
            }
        }
    }
    inventory
}

fn check_unique_xml_ids(doc: &Document, root: NodeId) -> Result<(), Malformed> {
    let mut seen = HashSet::new();
    for node in doc.descendants(root) {
        if !doc.is_element(node) {
            continue;
        }
        for attr in doc.attributes(node) {
            if !is_namespace_attr(&attr.name)
                && attr
                    .name
                    .rsplit(':')
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("id"))
                && (attr.value.is_empty() || !seen.insert(attr.value.as_str()))
            {
                return Err(Malformed::BadReference);
            }
        }
    }
    Ok(())
}

fn ds_children(doc: &Document, parent: NodeId, local: &str) -> Vec<NodeId> {
    doc.elements(parent)
        .filter(|&n| doc.namespace(n) == Some(NS_DSIG) && doc.local_name(n) == local)
        .collect()
}

fn is_namespace_attr(name: &str) -> bool {
    name == "xmlns" || name.starts_with("xmlns:")
}

fn attrs_allowed(doc: &Document, node: NodeId, allowed: &[&str]) -> bool {
    let mut seen = HashSet::new();
    doc.attributes(node).iter().all(|a| {
        seen.insert(a.name.as_str())
            && (is_namespace_attr(&a.name) || allowed.contains(&a.name.as_str()))
    })
}

fn valid_xml_ncname(id: &str) -> bool {
    let mut bytes = id.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn check_digest_algorithm(uri: &str) -> DigestAlgorithm {
    match uri {
        "http://www.w3.org/2000/09/xmldsig#sha1" => DigestAlgorithm::Sha1,
        "http://www.w3.org/2001/04/xmlenc#sha256" => DigestAlgorithm::Sha256,
        "http://www.w3.org/2001/04/xmldsig-more#sha384" => DigestAlgorithm::Sha384,
        "http://www.w3.org/2001/04/xmlenc#sha512" => DigestAlgorithm::Sha512,
        other => DigestAlgorithm::Other(other.to_string()),
    }
}

fn digest_hash(algorithm: &str) -> Option<x509::Hash> {
    Some(match algorithm {
        "http://www.w3.org/2000/09/xmldsig#sha1" => x509::Hash::Sha1,
        "http://www.w3.org/2001/04/xmlenc#sha256" => x509::Hash::Sha256,
        "http://www.w3.org/2001/04/xmldsig-more#sha384" => x509::Hash::Sha384,
        "http://www.w3.org/2001/04/xmlenc#sha512" => x509::Hash::Sha512,
        _ => return None,
    })
}

fn approx_element_bytes(doc: &Document, id: NodeId) -> usize {
    doc.descendants(id)
        .into_iter()
        .map(|n| {
            if doc.is_element(n) {
                doc.name(n).len() * 2
                    + doc
                        .attributes(n)
                        .iter()
                        .map(|a| a.name.len() + a.value.len() + 4)
                        .sum::<usize>()
                    + 5
            } else {
                doc.text(n).len()
            }
        })
        .sum()
}

type AnalysedSignature = (
    Option<String>,
    Option<SignatureAlgorithm>,
    Check,
    Vec<ReferenceReport>,
    Vec<Vec<u8>>,
    Option<String>,
    Option<pki::CertificatePolicyObservations>,
    Option<pki::CertificateLocationHints>,
    Vec<TimestampReport>,
);

fn analyse(package: &Package, part: &str) -> Result<AnalysedSignature, Malformed> {
    let bytes = package.read(part).map_err(|_| Malformed::Unreadable)?;
    if bytes.len() > MAX_SIGNATURE_XML_BYTES {
        return Err(Malformed::Unreadable);
    }
    let doc = Document::parse(&bytes).map_err(|_| Malformed::Xml)?;
    if doc.elements(Document::ROOT).count() != 1
        || doc
            .children(Document::ROOT)
            .iter()
            .any(|&n| matches!(doc.kind(n), NodeKind::Doctype | NodeKind::ProcessingInstruction))
    {
        return Err(Malformed::Xml);
    }
    let root = doc.root_element().ok_or(Malformed::NotSignature)?;
    if doc.local_name(root) != "Signature" || doc.namespace(root) != Some(NS_DSIG) {
        return Err(Malformed::NotSignature);
    }
    check_unique_xml_ids(&doc, root)?;
    let infos = ds_children(&doc, root, "SignedInfo");
    if infos.len() != 1 {
        return Err(Malformed::NoSignedInfo);
    }
    let signed_info = infos[0];
    let value_elements = ds_children(&doc, root, "SignatureValue");
    if value_elements.len() != 1 || doc.elements(value_elements[0]).next().is_some() {
        return Err(Malformed::NoSignatureValue);
    }
    let value_element = value_elements[0];
    let signature_value = decode_strict_base64(&doc.text(value_element)).ok_or(Malformed::BadBase64)?;
    let reference_elements = ds_children(&doc, signed_info, "Reference");
    if reference_elements.is_empty() {
        return Err(Malformed::NoReference);
    }
    if reference_elements.len() > MAX_REFERENCES {
        return Err(Malformed::BadReference);
    }
    let embedded_cert = pki::extract_single_embedded_certificate_from_doc(&doc).ok();
    let certificate_policies = embedded_cert
        .as_deref()
        .and_then(|der| pki::inspect_certificate_policies(der).ok());
    let certificate_locations = embedded_cert
        .as_deref()
        .and_then(|der| pki::inspect_certificate_location_hints(der).ok());

    // Identify the unique OPC package `<Object>` containing a `<Manifest>`, if present.
    let object_with_manifests: Vec<NodeId> = ds_children(&doc, root, "Object")
        .into_iter()
        .filter(|&obj| !ds_children(&doc, obj, "Manifest").is_empty())
        .collect();
    if object_with_manifests
        .iter()
        .any(|&obj| ds_children(&doc, obj, "Manifest").len() > 1)
    {
        return Err(Malformed::BadReference);
    }
    if object_with_manifests.len() > 1 {
        return Err(Malformed::BadReference);
    }
    let package_object = object_with_manifests.first().copied();
    let package_object_id = package_object.and_then(|obj| {
        doc.attr(obj, "Id")
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });

    let mut references = Vec::new();
    let mut manifests: Vec<NodeId> = Vec::new();
    let mut additional_bytes_processed = 0usize;

    for &r in &reference_elements {
        let uri = doc.attr(r, "URI");
        let is_package_object = package_object_id
            .as_deref()
            .is_some_and(|id| uri == Some(&format!("#{id}") as &str));
        let report = check_signed_info_reference(
            package,
            &doc,
            root,
            r,
            is_package_object,
            package_object,
            embedded_cert.as_deref(),
            &mut additional_bytes_processed,
        )?;
        references.push(report);

        if let Some(target) = uri
            .and_then(|u| u.strip_prefix('#'))
            .and_then(|id| find_by_id(&doc, root, id))
        {
            for m in doc.descendants(target)
                .into_iter()
                .filter(|&n| doc.is_element(n) && doc.local_name(n) == "Manifest")
            {
                if !manifests.contains(&m) {
                    manifests.push(m);
                }
            }
        }
    }
    for m in manifests {
        for r in doc.elements(m) {
            if doc.namespace(r) != Some(NS_DSIG) || doc.local_name(r) != "Reference" {
                return Err(Malformed::BadReference);
            }
            references.push(check_manifest_reference(package, &doc, root, r)?);
        }
    }

    let (signer, signature_algorithm, value, certificates) =
        check_signature_value(&doc, root, signed_info, &signature_value);
    let signing_time = doc
        .descendants(root)
        .into_iter()
        .find(|&n| doc.is_element(n) && doc.local_name(n) == "SignatureTime")
        .and_then(|t| doc.child(t, "Value"))
        .map(|v| doc.text(v).trim().to_string())
        .filter(|t| !t.is_empty());
    let timestamps = timestamp::inspect_timestamps(&doc, root, value_element);

    Ok((
        signer,
        signature_algorithm,
        value,
        references,
        certificates,
        signing_time,
        certificate_policies,
        certificate_locations,
        timestamps,
    ))
}

/// Check a direct `<SignedInfo>/<Reference>` (either the package object or an additional reference).
#[allow(clippy::too_many_arguments)]
fn check_signed_info_reference(
    package: &Package,
    doc: &Document,
    root: NodeId,
    reference: NodeId,
    is_package_object: bool,
    package_object: Option<NodeId>,
    embedded_cert: Option<&[u8]>,
    additional_bytes_processed: &mut usize,
) -> Result<ReferenceReport, Malformed> {
    let raw_uri = doc.attr(reference, "URI");
    let uri_present = raw_uri.is_some();
    let uri = raw_uri.unwrap_or("").to_string();
    if uri.len() > MAX_URI_BYTES {
        return Err(Malformed::BadReference);
    }
    let reference_type = doc.attr(reference, "Type").map(str::to_string);
    let is_xades = reference_type.as_deref() == Some(xades::XADES_SIGNED_PROPERTIES_TYPE);

    let methods = ds_children(doc, reference, "DigestMethod");
    let values = ds_children(doc, reference, "DigestValue");

    // Incomplete or non-standard additional references (e.g. URI-only placeholder in CLI tests) must report `Unsupported`
    // rather than failing the whole signature as malformed, while malformed package-object references stay `Malformed`.
    let (method_node, value_node) = match (methods.as_slice(), values.as_slice()) {
        ([m], [v]) => (*m, *v),
        _ if !is_package_object => {
            return Ok(ReferenceReport {
                uri,
                uri_present,
                in_manifest: false,
                is_package_object,
                reference_type,
                digest_algorithm: None,
                check: Check::Unsupported("missing DigestMethod or DigestValue".to_string()),
                content_type: None,
                selected_relationships: None,
                relationship_reference: None,
                xades: is_xades.then_some(xades::XadesObservations {
                    certificate_digest: xades::XadesDigest::Unsupported,
                    issuer_serial: xades::XadesIssuerSerial::Unsupported,
                }),
            });
        }
        _ => return Err(Malformed::BadReference),
    };

    let Some(method) = doc.attr(method_node, "Algorithm").map(str::to_string) else {
        if !is_package_object {
            return Ok(ReferenceReport {
                uri,
                uri_present,
                in_manifest: false,
                is_package_object,
                reference_type,
                digest_algorithm: None,
                check: Check::Unsupported("missing DigestMethod Algorithm".to_string()),
                content_type: None,
                selected_relationships: None,
                relationship_reference: None,
                xades: is_xades.then_some(xades::XadesObservations {
                    certificate_digest: xades::XadesDigest::Unsupported,
                    issuer_serial: xades::XadesIssuerSerial::Unsupported,
                }),
            });
        }
        return Err(Malformed::BadReference);
    };
    let digest_algorithm = Some(check_digest_algorithm(&method));

    let expected = match (
        doc.elements(value_node).next().is_none(),
        decode_strict_base64(&doc.text(value_node)),
    ) {
        (true, Some(bytes)) => bytes,
        _ => return Err(Malformed::BadBase64),
    };

    let transforms_nodes = ds_children(doc, reference, "Transforms");
    let transforms: Vec<NodeId> = transforms_nodes
        .first()
        .map(|&t| ds_children(doc, t, "Transform"))
        .unwrap_or_default();

    let children: Vec<_> = doc.elements(reference).collect();
    let valid_shape = if transforms_nodes.is_empty() {
        children.as_slice() == [method_node, value_node]
    } else {
        transforms_nodes.len() == 1
            && children.as_slice() == [transforms_nodes[0], method_node, value_node]
    };
    let fields_ok = valid_shape
        && doc.elements(method_node).next().is_none()
        && attrs_allowed(doc, method_node, &["Algorithm"])
        && attrs_allowed(doc, value_node, &[]);

    let mut xades_obs = None;

    let additional_transform_ok = transforms.is_empty()
        || (transforms.len() == 1
            && matches!(
                doc.attr(transforms[0], "Algorithm"),
                Some(
                    "http://www.w3.org/TR/2001/REC-xml-c14n-20010315"
                        | "http://www.w3.org/2006/12/xml-c14n11"
                        | "http://www.w3.org/2001/10/xml-exc-c14n#"
                )
            )
            && doc.elements(transforms[0]).next().is_none());

    let check = if !fields_ok {
        Check::Unsupported("malformed Reference markup".to_string())
    } else if !is_package_object && !additional_transform_ok {
        Check::Unsupported(
            transforms
                .first()
                .and_then(|&t| doc.attr(t, "Algorithm"))
                .unwrap_or("unsupported Transforms in SignedInfo reference")
                .to_string(),
        )
    } else {
        (|| -> Check {
            let Some(hash) = digest_hash(&method) else {
                return Check::Unsupported(method.clone());
            };
            if is_package_object {
                if let Some(ty) = &reference_type
                    && ty != "http://www.w3.org/2000/09/xmldsig#Object"
                {
                    return Check::Unsupported(ty.clone());
                }
                let Some(obj) = package_object else {
                    return Check::Uninspectable(Reason::TargetMissing);
                };
                match transformed(doc, &transforms, Cur::Node(obj)) {
                    Ok(bytes) => {
                        if hash.digest(&bytes) == expected {
                            Check::Match
                        } else {
                            Check::Mismatch
                        }
                    }
                    Err(c) => c,
                }
            } else if let Some(id) = uri.strip_prefix('#') {
                if !uri_present {
                    return Check::Unsupported("missing URI".to_string());
                }
                let target_opt = match reference_type.as_deref() {
                    Some("http://www.w3.org/2000/09/xmldsig#Object") => {
                        if !valid_xml_ncname(id) {
                            return Check::Unsupported(uri.clone());
                        }
                        let objs: Vec<_> = ds_children(doc, root, "Object")
                            .into_iter()
                            .filter(|&n| doc.attr(n, "Id") == Some(id))
                            .collect();
                        match objs.as_slice() {
                            [only] => Some(*only),
                            _ => return Check::Unsupported(uri.clone()),
                        }
                    }
                    Some(t) if t == xades::XADES_SIGNED_PROPERTIES_TYPE => {
                        if !valid_xml_ncname(id) {
                            return Check::Unsupported(uri.clone());
                        }
                        let Some(sig_id) = doc.attr(root, "Id").filter(|s| !s.is_empty()) else {
                            return Check::Unsupported("missing Signature Id for XAdES".to_string());
                        };
                        let sig_uri = format!("#{sig_id}");
                        let props: Vec<_> = ds_children(doc, root, "Object")
                            .into_iter()
                            .flat_map(|obj| doc.elements(obj).collect::<Vec<_>>())
                            .filter(|&qp| {
                                doc.namespace(qp) == Some(xades::XADES_NS)
                                    && doc.local_name(qp) == "QualifyingProperties"
                                    && doc.attr(qp, "Target") == Some(sig_uri.as_str())
                            })
                            .flat_map(|qp| doc.elements(qp).collect::<Vec<_>>())
                            .filter(|&sp| {
                                doc.namespace(sp) == Some(xades::XADES_NS)
                                    && doc.local_name(sp) == "SignedProperties"
                                    && doc.attr(sp, "Id") == Some(id)
                            })
                            .collect();
                        match props.as_slice() {
                            [only] => {
                                *additional_bytes_processed = additional_bytes_processed
                                    .saturating_add(approx_element_bytes(doc, *only));
                                if *additional_bytes_processed > MAX_ADDITIONAL_OBJECT_BYTES {
                                    return Check::Unsupported("additional object size exceeds limit".to_string());
                                }
                                if let Some(cert) = embedded_cert {
                                    xades_obs = Some(xades::inspect_signed_properties(doc, *only, cert));
                                } else {
                                    xades_obs = Some(xades::XadesObservations {
                                        certificate_digest: xades::XadesDigest::Unsupported,
                                        issuer_serial: xades::XadesIssuerSerial::Unsupported,
                                    });
                                }
                                Some(*only)
                            }
                            _ => return Check::Unsupported(uri.clone()),
                        }
                    }
                    Some(other) => return Check::Unsupported(other.to_string()),
                    None => {
                        // Type omitted (e.g. older System.IO.Packaging references): try direct Object Id first, then fallback to ID lookup.
                        let direct: Vec<_> = ds_children(doc, root, "Object")
                            .into_iter()
                            .filter(|&n| doc.attr(n, "Id") == Some(id))
                            .collect();
                        if direct.len() == 1 {
                            Some(direct[0])
                        } else {
                            find_by_id(doc, root, id)
                        }
                    }
                };
                let Some(target) = target_opt else {
                    return Check::Uninspectable(Reason::TargetMissing);
                };
                if reference_type.as_deref() == Some("http://www.w3.org/2000/09/xmldsig#Object") {
                    *additional_bytes_processed =
                        additional_bytes_processed.saturating_add(approx_element_bytes(doc, target));
                    if *additional_bytes_processed > MAX_ADDITIONAL_OBJECT_BYTES {
                        return Check::Unsupported("additional object size exceeds limit".to_string());
                    }
                }
                match transformed(doc, &transforms, Cur::Node(target)) {
                    Ok(bytes) => {
                        if hash.digest(&bytes) == expected {
                            Check::Match
                        } else {
                            Check::Mismatch
                        }
                    }
                    Err(c) => c,
                }
            } else if uri.is_empty() {
                Check::Unsupported("URI=\"\"".to_string())
            } else if has_scheme(&uri) {
                Check::Uninspectable(Reason::External)
            } else {
                let name = part_name(&uri);
                if !package.contains(&name) {
                    Check::PartMissing
                } else {
                    match package.read(&name) {
                        Ok(b) => match transformed(doc, &transforms, Cur::Bytes(b)) {
                            Ok(bytes) => {
                                if hash.digest(&bytes) == expected {
                                    Check::Match
                                } else {
                                    Check::Mismatch
                                }
                            }
                            Err(c) => c,
                        },
                        Err(_) => Check::PartMissing,
                    }
                }
            }
        })()
    };

    if is_xades && xades_obs.is_none() {
        xades_obs = Some(xades::XadesObservations {
            certificate_digest: xades::XadesDigest::Unsupported,
            issuer_serial: xades::XadesIssuerSerial::Unsupported,
        });
    }

    Ok(ReferenceReport {
        uri,
        uri_present,
        in_manifest: false,
        is_package_object,
        reference_type,
        digest_algorithm,
        check,
        content_type: None,
        selected_relationships: None,
        relationship_reference: None,
        xades: xades_obs,
    })
}

/// Check a `<Manifest>/<Reference>` entry.
fn check_manifest_reference(
    package: &Package,
    doc: &Document,
    root: NodeId,
    reference: NodeId,
) -> Result<ReferenceReport, Malformed> {
    let raw_uri = doc.attr(reference, "URI");
    let uri_present = raw_uri.is_some();
    let uri = raw_uri.unwrap_or("").to_string();
    if uri.len() > MAX_URI_BYTES {
        return Err(Malformed::BadReference);
    }
    let reference_type = doc.attr(reference, "Type").map(str::to_string);
    let methods = ds_children(doc, reference, "DigestMethod");
    let values = ds_children(doc, reference, "DigestValue");
    if methods.len() != 1 || values.len() != 1 {
        return Err(Malformed::BadReference);
    }
    let method_node = methods[0];
    let value_node = values[0];
    let method = doc
        .attr(method_node, "Algorithm")
        .ok_or(Malformed::BadReference)?
        .to_string();
    if doc.elements(value_node).next().is_some() {
        return Err(Malformed::BadBase64);
    }
    let expected = decode_strict_base64(&doc.text(value_node)).ok_or(Malformed::BadBase64)?;
    let digest_algorithm = Some(check_digest_algorithm(&method));

    let transforms_nodes = ds_children(doc, reference, "Transforms");
    let transforms: Vec<NodeId> = transforms_nodes
        .first()
        .map(|&t| ds_children(doc, t, "Transform"))
        .unwrap_or_default();

    let children: Vec<_> = doc.elements(reference).collect();
    let valid_shape = if transforms_nodes.is_empty() {
        children.as_slice() == [method_node, value_node]
    } else {
        transforms_nodes.len() == 1
            && !transforms.is_empty()
            && doc.elements(transforms_nodes[0]).count() == transforms.len()
            && attrs_allowed(doc, transforms_nodes[0], &[])
            && children.as_slice() == [transforms_nodes[0], method_node, value_node]
    };
    let valid_fields = valid_shape
        && doc.elements(method_node).next().is_none()
        && attrs_allowed(doc, method_node, &["Algorithm"])
        && attrs_allowed(doc, value_node, &[]);

    let part_ref = uri.strip_prefix('/').and_then(|u| u.split_once("?ContentType="));
    let content_type = Some(match part_ref {
        Some((path, signed_ct))
            if !path.is_empty()
                && !signed_ct.is_empty()
                && !path.contains(['%', '\\', '#', ':'])
                && !signed_ct.contains(['%', '&', '#']) =>
        {
            match package.content_type(path).ok().flatten() {
                Some(actual) if actual.eq_ignore_ascii_case(signed_ct) => ContentTypeCheck::Matches,
                Some(_) => ContentTypeCheck::Differs,
                None => ContentTypeCheck::Missing,
            }
        }
        _ => ContentTypeCheck::Unsupported,
    });

    let mut relationship_reference: Option<RelationshipReference> = None;
    let mut selected_relationships: Option<SelectedRelationships> = None;

    let check = if !valid_fields || transforms_nodes.len() > 1 {
        if part_name(&uri).ends_with(".rels") {
            relationship_reference = Some(RelationshipReference::Unsupported);
        }
        Check::Unsupported("malformed manifest reference".to_string())
    } else {
        let Some(hash) = digest_hash(&method) else {
            return Ok(ReferenceReport {
                uri,
                uri_present,
                in_manifest: true,
                is_package_object: false,
                reference_type,
                digest_algorithm,
                check: Check::Unsupported(method),
                content_type,
                selected_relationships: None,
                relationship_reference: None,
                xades: None,
            });
        };

        if let Some(id) = uri.strip_prefix('#') {
            match find_by_id(doc, root, id) {
                Some(n) => match transformed(doc, &transforms, Cur::Node(n)) {
                    Ok(bytes) => {
                        if hash.digest(&bytes) == expected {
                            Check::Match
                        } else {
                            Check::Mismatch
                        }
                    }
                    Err(c) => c,
                },
                None => Check::Uninspectable(Reason::TargetMissing),
            }
        } else if uri.is_empty() {
            Check::Unsupported("URI=\"\"".to_string())
        } else if has_scheme(&uri) {
            Check::Uninspectable(Reason::External)
        } else {
            let name = part_name(&uri);
            if name.is_empty()
                || name.contains(['\\', ':'])
                || name.split('/').any(|s| s.is_empty() || s == "." || s == "..")
            {
                if name.ends_with(".rels") {
                    relationship_reference = Some(RelationshipReference::Unsupported);
                }
                Check::Unsupported(uri.clone())
            } else if !package.contains(&name) {
                if name.ends_with(".rels") {
                    relationship_reference = Some(RelationshipReference::Unsupported);
                }
                Check::PartMissing
            } else if name.ends_with(".rels") {
                if transforms_nodes.is_empty() {
                    relationship_reference = Some(RelationshipReference::WholePart);
                    match package.read(&name) {
                        Ok(bytes) => {
                            if hash.digest(&bytes) == expected {
                                Check::Match
                            } else {
                                Check::Mismatch
                            }
                        }
                        Err(_) => Check::PartMissing,
                    }
                } else {
                    match canonicalize_relationship_transform(package, &name, doc, transforms_nodes[0]) {
                        Ok(Some((bytes, selection, selected))) => {
                            relationship_reference = Some(RelationshipReference::Filtered(selection));
                            selected_relationships = Some(selected);
                            if hash.digest(&bytes) == expected {
                                Check::Match
                            } else {
                                Check::Mismatch
                            }
                        }
                        Ok(None) | Err(_) => {
                            relationship_reference = Some(RelationshipReference::Unsupported);
                            Check::Unsupported("relationship-transform".to_string())
                        }
                    }
                }
            } else if !transforms_nodes.is_empty() {
                Check::Unsupported("transforms on non-relationship part".to_string())
            } else {
                match package.read(&name) {
                    Ok(bytes) => {
                        if hash.digest(&bytes) == expected {
                            Check::Match
                        } else {
                            Check::Mismatch
                        }
                    }
                    Err(_) => Check::PartMissing,
                }
            }
        }
    };

    Ok(ReferenceReport {
        uri,
        uri_present,
        in_manifest: true,
        is_package_object: false,
        reference_type,
        digest_algorithm,
        check,
        content_type,
        selected_relationships,
        relationship_reference,
        xades: None,
    })
}

/// Strictly canonicalize a `.rels` part under OPC RelationshipTransform + Inclusive C14N 1.0,
/// rejecting ambiguous attributes, unknown transforms, or Markup Compatibility extensions.
pub(crate) fn canonicalize_relationship_transform(
    package: &Package,
    path: &str,
    signature: &Document,
    transforms: NodeId,
) -> Result<Option<(Vec<u8>, RelationshipSelection, SelectedRelationships)>, crate::Error> {
    if !path.ends_with(".rels") {
        return Ok(None);
    }
    let content_allowed = |doc: &Document, node: NodeId| {
        doc.children(node).iter().all(|&n| match doc.kind(n) {
            NodeKind::Element | NodeKind::Comment => true,
            NodeKind::Text | NodeKind::CData => {
                doc.text(n).trim_matches([' ', '\t', '\n', '\r']).is_empty()
            }
            _ => false,
        })
    };
    let steps: Vec<_> = signature.elements(transforms).collect();
    if !attrs_allowed(signature, transforms, &[]) || !content_allowed(signature, transforms) {
        return Ok(None);
    }
    if !(steps.len() == 1 || steps.len() == 2) {
        return Ok(None);
    }
    for &step in &steps {
        if signature.local_name(step) != "Transform"
            || signature.namespace(step) != Some(NS_DSIG)
            || !attrs_allowed(signature, step, &["Algorithm"])
            || !content_allowed(signature, step)
        {
            return Ok(None);
        }
    }
    if !matches!(
        signature.attr(steps[0], "Algorithm"),
        Some(RELATIONSHIP_TRANSFORM | RELATIONSHIP_TRANSFORM_2005)
    ) {
        return Ok(None);
    }
    if let Some(&c14n_step) = steps.get(1) {
        if !matches!(
            signature.attr(c14n_step, "Algorithm"),
            Some("http://www.w3.org/TR/2001/REC-xml-c14n-20010315" | "http://www.w3.org/2006/12/xml-c14n11")
        ) || signature.elements(c14n_step).next().is_some()
        {
            return Ok(None);
        }
    }

    let mut ids_set = HashSet::new();
    let mut types_set = HashSet::new();
    let mut ids_vec = Vec::new();
    let mut types_vec = Vec::new();
    for selector in signature.elements(steps[0]) {
        if signature.namespace(selector) != Some(OPC_DS)
            || signature.elements(selector).next().is_some()
            || !content_allowed(signature, selector)
        {
            return Ok(None);
        }
        match signature.local_name(selector) {
            "RelationshipReference" if attrs_allowed(signature, selector, &["SourceId"]) => {
                match signature.attr(selector, "SourceId") {
                    Some(s) if !s.is_empty() => {
                        if ids_set.insert(s) {
                            ids_vec.push(s.to_string());
                        }
                    }
                    _ => return Ok(None),
                }
            }
            "RelationshipsGroupReference" if attrs_allowed(signature, selector, &["SourceType"]) => {
                match signature.attr(selector, "SourceType") {
                    Some(s) if !s.is_empty() => {
                        if types_set.insert(s) {
                            types_vec.push(s.to_string());
                        }
                    }
                    _ => return Ok(None),
                }
            }
            _ => return Ok(None),
        }
    }
    if ids_set.is_empty() && types_set.is_empty() {
        return Ok(None);
    }
    let rels = package.xml(path)?;
    let root = rels
        .root_element()
        .ok_or_else(|| crate::Error::new("Empty relationships part"))?;
    if rels.local_name(root) != "Relationships"
        || rels.namespace(root) != Some(RELATIONSHIPS_NS)
        || !attrs_allowed(&rels, root, &[])
        || !content_allowed(&rels, root)
        || rels
            .children(Document::ROOT)
            .iter()
            .any(|&n| matches!(rels.kind(n), NodeKind::Doctype | NodeKind::ProcessingInstruction))
    {
        return Ok(None);
    }
    let mut seen = HashSet::new();
    let mut matched_types = HashSet::new();
    let mut selected = Vec::new();
    let mut selection = RelationshipSelection {
        selected: 0,
        unselected: 0,
        unmatched_id_selectors: 0,
        unmatched_type_selectors: 0,
        selected_examples: Vec::new(),
        unselected_examples: Vec::new(),
        examples_truncated: false,
    };
    for n in rels.elements(root) {
        if rels.local_name(n) != "Relationship"
            || rels.namespace(n) != Some(RELATIONSHIPS_NS)
            || !attrs_allowed(&rels, n, &["Id", "Type", "Target", "TargetMode"])
            || rels.elements(n).next().is_some()
            || !content_allowed(&rels, n)
        {
            return Ok(None);
        }
        let (Some(id), Some(kind), Some(target)) =
            (rels.attr(n, "Id"), rels.attr(n, "Type"), rels.attr(n, "Target"))
        else {
            return Ok(None);
        };
        if id.is_empty() || kind.is_empty() || target.is_empty() || !seen.insert(id) {
            return Ok(None);
        }
        let mode = rels.attr(n, "TargetMode").unwrap_or("Internal");
        if mode != "Internal" && mode != "External" {
            return Ok(None);
        }
        if types_set.contains(kind) {
            matched_types.insert(kind);
        }
        let is_selected = ids_set.contains(id) || types_set.contains(kind);
        let (count, examples) = if is_selected {
            (&mut selection.selected, &mut selection.selected_examples)
        } else {
            (&mut selection.unselected, &mut selection.unselected_examples)
        };
        *count += 1;
        if examples.len() < 8 {
            let mut chars = id.chars();
            let mut value: String = chars.by_ref().take(200).collect();
            if chars.next().is_some() {
                value.push('…');
                selection.examples_truncated = true;
            }
            examples.push(value);
        } else {
            selection.examples_truncated = true;
        }
        if is_selected {
            selected.push((id, kind, target, mode));
        }
    }
    selection.unmatched_id_selectors = ids_set.difference(&seen).count();
    selection.unmatched_type_selectors = types_set.difference(&matched_types).count();
    selected.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = format!("<Relationships xmlns=\"{RELATIONSHIPS_NS}\">");
    for (id, kind, target, mode) in selected {
        out.push_str("<Relationship Id=\"");
        c14n::escape_attribute(id, &mut out);
        out.push_str("\" Target=\"");
        c14n::escape_attribute(target, &mut out);
        out.push_str("\" TargetMode=\"");
        c14n::escape_attribute(mode, &mut out);
        out.push_str("\" Type=\"");
        c14n::escape_attribute(kind, &mut out);
        out.push_str("\"></Relationship>");
    }
    out.push_str("</Relationships>");
    Ok(Some((
        out.into_bytes(),
        selection,
        SelectedRelationships {
            ids: ids_vec,
            types: types_vec,
        },
    )))
}

/// The DER of the certificates in `KeyInfo`, in the order written (those that are not base64 are left out).
fn certificate_ders(doc: &Document, root: NodeId) -> Vec<Vec<u8>> {
    let Some(key_info) = doc.child(root, "KeyInfo") else {
        return Vec::new();
    };
    doc.descendants(key_info)
        .into_iter()
        .filter(|&n| doc.is_element(n) && doc.local_name(n) == "X509Certificate")
        .filter_map(|n| decode_strict_base64(&doc.text(n)))
        .collect()
}

fn find_by_id(doc: &Document, root: NodeId, id: &str) -> Option<NodeId> {
    doc.descendants(root)
        .into_iter()
        .find(|&n| {
            doc.is_element(n)
                && ["Id", "ID", "id"]
                    .iter()
                    .any(|a| doc.attr(n, a) == Some(id))
        })
}

pub(crate) enum Algorithm {
    Inclusive,
    Exclusive,
}

pub(crate) fn canonicalization(algorithm: &str) -> Result<Algorithm, Check> {
    match algorithm {
        "http://www.w3.org/TR/2001/REC-xml-c14n-20010315"
        | "http://www.w3.org/2006/12/xml-c14n11" => Ok(Algorithm::Inclusive),
        "http://www.w3.org/2001/10/xml-exc-c14n#" => Ok(Algorithm::Exclusive),
        other => Err(Check::Unsupported(other.to_string())),
    }
}

enum Cur {
    Bytes(Vec<u8>),
    Xml(Box<Document>),
    Node(NodeId),
}

fn has_scheme(uri: &str) -> bool {
    match uri.find(':') {
        Some(i) => {
            i > 0
                && !uri[..i].contains(['/', '?', '#'])
                && uri[..i]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        }
        None => false,
    }
}

/// The part a reference URI names (`/word/document.xml?ContentType=…` is `word/document.xml`).
fn part_name(uri: &str) -> String {
    let path = uri.split(['?', '#']).next().unwrap_or(uri);
    let decoded = percent_decode(path);
    decoded.trim_start_matches('/').to_string()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    // limit-ok: the text given (in memory)
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn transformed(doc: &Document, transforms: &[NodeId], start: Cur) -> Result<Vec<u8>, Check> {
    let mut cur = start;
    for &t in transforms {
        let algorithm = doc.attr(t, "Algorithm").unwrap_or("");
        match algorithm {
            RELATIONSHIP_TRANSFORM | RELATIONSHIP_TRANSFORM_2005 => {
                let Cur::Bytes(bytes) = &cur else {
                    return Err(Check::Unsupported(algorithm.to_string()));
                };
                cur = Cur::Xml(Box::new(relationship_transform_doc(doc, t, bytes)?));
            }
            other => {
                let exclusive = match canonicalization(other) {
                    Ok(Algorithm::Exclusive) => true,
                    Ok(Algorithm::Inclusive) => false,
                    Err(c) => return Err(c),
                };
                if doc.children_named(t, "InclusiveNamespaces").next().is_some() {
                    return Err(Check::Unsupported("InclusiveNamespaces".to_string()));
                }
                cur = Cur::Bytes(match cur {
                    Cur::Node(n) => c14n::canonicalize_subtree(doc, n, exclusive),
                    Cur::Xml(d) => c14n::canonicalize_document(&d, exclusive),
                    Cur::Bytes(b) => {
                        let d = Document::parse(&b).map_err(|_| Check::Uninspectable(Reason::NotXml))?;
                        c14n::canonicalize_document(&d, exclusive)
                    }
                });
            }
        }
    }
    Ok(match cur {
        Cur::Bytes(b) => b,
        Cur::Xml(d) => c14n::canonicalize_document(&d, false),
        Cur::Node(n) => c14n::canonicalize_subtree(doc, n, false),
    })
}

fn relationship_transform_doc(doc: &Document, transform: NodeId, rels: &[u8]) -> Result<Document, Check> {
    let rels_doc = Document::parse(rels).map_err(|_| Check::Uninspectable(Reason::NotXml))?;
    let Some(rels_root) = rels_doc.root_element() else {
        return Err(Check::Uninspectable(Reason::NotXml));
    };
    let mut ids: Vec<&str> = Vec::new();
    let mut types: Vec<&str> = Vec::new();
    for n in doc.elements(transform) {
        match doc.local_name(n) {
            "RelationshipReference" => ids.extend(doc.attr(n, "SourceId")),
            "RelationshipsGroupReference" => types.extend(doc.attr(n, "SourceType")),
            _ => {}
        }
    }
    let mut chosen: Vec<(String, String, String, String)> = Vec::new();
    for r in rels_doc.children_named(rels_root, "Relationship") {
        let id = rels_doc.attr(r, "Id").unwrap_or("");
        let kind = rels_doc.attr(r, "Type").unwrap_or("");
        if ids.contains(&id) || types.contains(&kind) {
            let mode = rels_doc.attr(r, "TargetMode").unwrap_or("Internal");
            chosen.push((
                id.to_string(),
                kind.to_string(),
                rels_doc.attr(r, "Target").unwrap_or("").to_string(),
                mode.to_string(),
            ));
        }
    }
    chosen.sort_by(|a, b| a.0.cmp(&b.0));
    let mut text = format!("<Relationships xmlns=\"{RELATIONSHIPS_NS}\">");
    for (id, kind, target, mode) in chosen {
        text.push_str("<Relationship Id=\"");
        c14n::escape_attribute(&id, &mut text);
        text.push_str("\" Type=\"");
        c14n::escape_attribute(&kind, &mut text);
        text.push_str("\" Target=\"");
        c14n::escape_attribute(&target, &mut text);
        text.push_str("\" TargetMode=\"");
        c14n::escape_attribute(&mode, &mut text);
        text.push_str("\"/>");
    }
    text.push_str("</Relationships>");
    Document::parse(text.as_bytes()).map_err(|_| Check::Uninspectable(Reason::NotXml))
}

/// Accept only the RFC 9231 SHA-256 / MGF1-SHA256 / salt 32 / trailer 1
/// subset, including its XML defaults. Unknown or ambiguous markup is refused.
fn supported_parameterized_xml_pss(doc: &Document, method: NodeId) -> bool {
    const PSS: &str = "http://www.w3.org/2007/05/xmldsig-more#";
    const SHA256_URI: &str = "http://www.w3.org/2001/04/xmlenc#sha256";
    let whitespace_or_element = |node: NodeId| {
        doc.children(node).iter().all(|&n| {
            doc.is_element(n)
                || (matches!(doc.kind(n), NodeKind::Text | NodeKind::CData)
                    && doc
                        .text(n)
                        .trim_matches([' ', '\t', '\n', '\r'])
                        .is_empty())
        })
    };
    let attrs_only_algorithm = |node: NodeId| {
        doc.attributes(node)
            .iter()
            .all(|a| a.name == "Algorithm" || is_namespace_attr(&a.name))
            && doc.attr(node, "Algorithm").is_some()
    };
    let attrs_only_none = |node: NodeId| doc.attributes(node).iter().all(|a| is_namespace_attr(&a.name));
    let digest_is_sha256 = |node: NodeId| {
        doc.namespace(node) == Some(NS_DSIG)
            && doc.local_name(node) == "DigestMethod"
            && attrs_only_algorithm(node)
            && doc.attr(node, "Algorithm") == Some(SHA256_URI)
            && doc.elements(node).next().is_none()
            && whitespace_or_element(node)
    };
    if !attrs_only_algorithm(method) || !whitespace_or_element(method) {
        return false;
    }
    let nodes: Vec<_> = doc.elements(method).collect();
    if nodes.is_empty() {
        return true;
    }
    let [params] = nodes.as_slice() else {
        return false;
    };
    if doc.namespace(*params) != Some(PSS)
        || doc.local_name(*params) != "RSAPSSParams"
        || !attrs_only_none(*params)
        || !whitespace_or_element(*params)
    {
        return false;
    }
    let mut previous = 0u8;
    for field in doc.elements(*params) {
        let position = match (doc.namespace(field), doc.local_name(field)) {
            (Some(NS_DSIG), "DigestMethod") => {
                if !digest_is_sha256(field) {
                    return false;
                }
                1
            }
            (Some(PSS), "MaskGenerationFunction") => {
                let has_alg_only = doc
                    .attributes(field)
                    .iter()
                    .all(|a| a.name == "Algorithm" || is_namespace_attr(&a.name));
                if !has_alg_only
                    || doc
                        .attr(field, "Algorithm")
                        .is_some_and(|a| a != "http://www.w3.org/2007/05/xmldsig-more#MGF1")
                    || !whitespace_or_element(field)
                {
                    return false;
                }
                let children: Vec<_> = doc.elements(field).collect();
                if children.len() > 1 || children.first().is_some_and(|&n| !digest_is_sha256(n)) {
                    return false;
                }
                2
            }
            (Some(PSS), "SaltLength") | (Some(PSS), "TrailerField") => {
                if !attrs_only_none(field)
                    || doc
                        .children(field)
                        .iter()
                        .any(|&n| !matches!(doc.kind(n), NodeKind::Text | NodeKind::CData))
                {
                    return false;
                }
                let text = doc.text(field);
                let value = text.trim_matches([' ', '\t', '\n', '\r']);
                if doc.local_name(field) == "SaltLength" {
                    if value != "32" {
                        return false;
                    }
                    3
                } else {
                    if value != "1" {
                        return false;
                    }
                    4
                }
            }
            _ => return false,
        };
        if position <= previous {
            return false;
        }
        previous = position;
    }
    true
}

/// Verify `SignatureValue` over `SignedInfo`, returning `(signer_name, signature_algorithm, check, certificates)`.
///
/// Security invariant (#232 G1 / R31): `KeyInfo` is outside `SignedInfo`, so an attacker can prepend an
/// unrelated trusted certificate in front of their own. We therefore test parsed `X509Certificate`s first
/// and move the certificate whose public key actually verified the signature value to `certificates[0]`
/// (keeping the remaining `KeyInfo` certificates as intermediates). If only a bare `RSAKeyValue` verifies
/// the signature and no `X509Certificate` matches, `certificates` is returned empty so a decoy certificate
/// is never handed to the trust engine.
fn check_signature_value(
    doc: &Document,
    root: NodeId,
    signed_info: NodeId,
    signature: &[u8],
) -> (Option<String>, Option<SignatureAlgorithm>, Check, Vec<Vec<u8>>) {
    let mut cert_ders: Vec<Vec<u8>> = Vec::new();
    let mut parsed_certs: Vec<(usize, x509::Certificate)> = Vec::new();
    let mut bare_keys: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut unreadable = false;
    if let Some(key_info) = doc.child(root, "KeyInfo") {
        for n in doc.descendants(key_info) {
            if !doc.is_element(n) {
                continue;
            }
            match doc.local_name(n) {
                "X509Certificate" => {
                    if doc.elements(n).next().is_some() {
                        unreadable = true;
                    } else {
                        match decode_strict_base64(&doc.text(n)) {
                            Some(der) => {
                                let idx = cert_ders.len();
                                let parsed = x509::parse_certificate(&der);
                                cert_ders.push(der);
                                match parsed {
                                    Some(c) => parsed_certs.push((idx, c)),
                                    None => unreadable = true,
                                }
                            }
                            None => unreadable = true,
                        }
                    }
                }
                "RSAKeyValue" => {
                    let part = |name: &str| {
                        doc.child(n, name)
                            .and_then(|e| decode_strict_base64(&doc.text(e)))
                    };
                    if let (Some(modulus), Some(exponent)) = (part("Modulus"), part("Exponent")) {
                        bare_keys.push((modulus, exponent));
                    } else {
                        unreadable = true;
                    }
                }
                _ => {}
            }
        }
    }
    let first_signer = parsed_certs.iter().find_map(|(_, c)| c.subject.clone());

    let c14n_nodes = ds_children(doc, signed_info, "CanonicalizationMethod");
    if c14n_nodes.len() != 1 {
        return (first_signer, None, Check::Unsupported("missing CanonicalizationMethod".to_string()), cert_ders);
    }
    let method = doc.attr(c14n_nodes[0], "Algorithm").unwrap_or("");
    let exclusive = match canonicalization(method) {
        Ok(Algorithm::Exclusive) => true,
        Ok(Algorithm::Inclusive) => false,
        Err(c) => return (first_signer, None, c, cert_ders),
    };
    if doc.elements(c14n_nodes[0]).next().is_some() {
        return (
            first_signer,
            None,
            Check::Unsupported("CanonicalizationMethod parameters".to_string()),
            cert_ders,
        );
    }

    let sig_method_nodes = ds_children(doc, signed_info, "SignatureMethod");
    if sig_method_nodes.len() != 1 {
        return (first_signer, None, Check::Unsupported("missing SignatureMethod".to_string()), cert_ders);
    }
    let sig_method_node = sig_method_nodes[0];
    let signature_method = doc.attr(sig_method_node, "Algorithm").unwrap_or("");

    #[derive(Clone, Copy)]
    enum SignatureKind {
        Rsa(x509::Hash),
        RsaPssSha256,
        Ecdsa(x509::Hash),
    }

    let (sig_kind, base_alg) = match signature_method {
        "http://www.w3.org/2000/09/xmldsig#rsa-sha1" => (
            SignatureKind::Rsa(x509::Hash::Sha1),
            SignatureAlgorithm::RsaSha1 { key_bits: 0 },
        ),
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256" => {
            (SignatureKind::Rsa(x509::Hash::Sha256), SignatureAlgorithm::RsaSha256)
        }
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha384" => {
            (SignatureKind::Rsa(x509::Hash::Sha384), SignatureAlgorithm::RsaSha384)
        }
        "http://www.w3.org/2001/04/xmldsig-more#rsa-sha512" => {
            (SignatureKind::Rsa(x509::Hash::Sha512), SignatureAlgorithm::RsaSha512)
        }
        "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256" => {
            (SignatureKind::Ecdsa(x509::Hash::Sha256), SignatureAlgorithm::EcdsaP256)
        }
        "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha384" => {
            (SignatureKind::Ecdsa(x509::Hash::Sha384), SignatureAlgorithm::EcdsaP384)
        }
        "http://www.w3.org/2007/05/xmldsig-more#sha256-rsa-MGF1" => {
            (SignatureKind::RsaPssSha256, SignatureAlgorithm::RsaPssSha256)
        }
        "http://www.w3.org/2007/05/xmldsig-more#rsa-pss" => {
            if !supported_parameterized_xml_pss(doc, sig_method_node) {
                return (
                    first_signer,
                    Some(SignatureAlgorithm::Other(signature_method.to_string())),
                    Check::Unsupported(signature_method.to_string()),
                    cert_ders,
                );
            }
            (SignatureKind::RsaPssSha256, SignatureAlgorithm::RsaPssSha256)
        }
        other => {
            return (
                first_signer,
                Some(SignatureAlgorithm::Other(other.to_string())),
                Check::Unsupported(other.to_string()),
                cert_ders,
            );
        }
    };
    if signature_method != "http://www.w3.org/2007/05/xmldsig-more#rsa-pss"
        && doc.elements(sig_method_node).next().is_some()
    {
        return (
            first_signer,
            Some(base_alg),
            Check::Unsupported(signature_method.to_string()),
            cert_ders,
        );
    }

    if parsed_certs.is_empty() && bare_keys.is_empty() {
        return (
            first_signer,
            Some(base_alg),
            Check::Uninspectable(if unreadable { Reason::BadKey } else { Reason::NoKey }),
            cert_ders,
        );
    }
    let message = c14n::canonicalize_subtree(doc, signed_info, exclusive);
    let mut other_key = None;
    let mut any_matching_family = false;
    let mut matched_bits = None;
    let promote = |ders: &mut Vec<Vec<u8>>, idx: usize| {
        if idx > 0 {
            let verifying = ders.remove(idx);
            ders.insert(0, verifying);
        }
    };
    // Test X509Certificate keys first so Microsoft Office's leading RSAKeyValue never hides which certificate signed.
    for (idx, c) in &parsed_certs {
        match (sig_kind, &c.key) {
            (SignatureKind::Rsa(hash), x509::PublicKey::Rsa { modulus, exponent }) => {
                let bits = x509::rsa_modulus_bits(modulus);
                let min_bits = if hash == x509::Hash::Sha1 { 1024 } else { 2048 };
                if !(min_bits..=8192).contains(&bits) {
                    other_key = Some(format!("RSA {bits} bits"));
                    continue;
                }
                any_matching_family = true;
                matched_bits = Some(bits);
                if x509::rsa_pkcs1_v15_verify(modulus, exponent, hash, &message, signature) {
                    let alg = if hash == x509::Hash::Sha1 {
                        SignatureAlgorithm::RsaSha1 { key_bits: bits }
                    } else {
                        base_alg.clone()
                    };
                    promote(&mut cert_ders, *idx);
                    return (c.subject.clone().or(first_signer), Some(alg), Check::Match, cert_ders);
                }
            }
            (SignatureKind::RsaPssSha256, x509::PublicKey::Rsa { modulus, exponent }) => {
                if let Some(ok) = x509::rsa_pss_sha256_verify(modulus, exponent, &message, signature) {
                    any_matching_family = true;
                    if ok {
                        promote(&mut cert_ders, *idx);
                        return (
                            c.subject.clone().or(first_signer),
                            Some(SignatureAlgorithm::RsaPssSha256),
                            Check::Match,
                            cert_ders,
                        );
                    }
                } else {
                    other_key = Some("RSA key size".to_string());
                }
            }
            (SignatureKind::Ecdsa(hash), x509::PublicKey::Ec { curve_oid, sec1_bytes }) => {
                if let Some(ok) = x509::ecdsa_verify(curve_oid, sec1_bytes, hash, &message, signature) {
                    any_matching_family = true;
                    if ok {
                        promote(&mut cert_ders, *idx);
                        return (
                            c.subject.clone().or(first_signer),
                            Some(base_alg.clone()),
                            Check::Match,
                            cert_ders,
                        );
                    }
                } else {
                    other_key = Some(curve_oid.clone());
                }
            }
            (_, x509::PublicKey::Rsa { .. }) => other_key = Some("RSA".to_string()),
            (_, x509::PublicKey::Ec { curve_oid, .. }) => other_key = Some(curve_oid.clone()),
            (_, x509::PublicKey::Other(oid)) => other_key = Some(oid.clone()),
        }
    }
    for (modulus, exponent) in &bare_keys {
        match sig_kind {
            SignatureKind::Rsa(hash) => {
                let bits = x509::rsa_modulus_bits(modulus);
                let min_bits = if hash == x509::Hash::Sha1 { 1024 } else { 2048 };
                if !(min_bits..=8192).contains(&bits) {
                    other_key = Some(format!("RSA {bits} bits"));
                    continue;
                }
                any_matching_family = true;
                matched_bits = Some(bits);
                if x509::rsa_pkcs1_v15_verify(modulus, exponent, hash, &message, signature) {
                    let alg = if hash == x509::Hash::Sha1 {
                        SignatureAlgorithm::RsaSha1 { key_bits: bits }
                    } else {
                        base_alg.clone()
                    };
                    // Verified only by a bare RSAKeyValue that matches no X509Certificate: do not attribute it to an unrelated certificate.
                    return (None, Some(alg), Check::Match, Vec::new());
                }
            }
            SignatureKind::RsaPssSha256 => {
                if let Some(ok) = x509::rsa_pss_sha256_verify(modulus, exponent, &message, signature) {
                    any_matching_family = true;
                    if ok {
                        return (None, Some(SignatureAlgorithm::RsaPssSha256), Check::Match, Vec::new());
                    }
                } else {
                    other_key = Some("RSA key size".to_string());
                }
            }
            SignatureKind::Ecdsa(_) => other_key = Some("RSA".to_string()),
        }
    }
    let resolved_alg = match (sig_kind, matched_bits) {
        (SignatureKind::Rsa(x509::Hash::Sha1), Some(key_bits)) => SignatureAlgorithm::RsaSha1 { key_bits },
        _ => base_alg,
    };
    if any_matching_family {
        (first_signer, Some(resolved_alg), Check::Mismatch, cert_ders)
    } else {
        (
            first_signer,
            Some(resolved_alg),
            Check::Unsupported(format!("public key {}", other_key.unwrap_or_default())),
            cert_ders,
        )
    }
}

/// Cryptographic verification summary for a standalone `<ds:Signature>` element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandaloneXmlSigCheck {
    pub id: Option<String>,
    pub signer: Option<String>,
    pub signature_check: Check,
    pub reference_checks: Vec<(String, Check)>,
}

enum IdLookup {
    Found(NodeId),
    Missing,
    Duplicate,
}

fn find_element_by_id(doc: &Document, id_val: &str) -> IdLookup {
    let Some(root) = doc.root_element() else {
        return IdLookup::Missing;
    };
    let mut found = None;
    for node in doc.descendants(root) {
        if doc.is_element(node)
            && (doc.attr(node, "Id") == Some(id_val)
                || doc.attr(node, "ID") == Some(id_val)
                || doc.attr(node, "id") == Some(id_val))
        {
            if found.is_some() {
                return IdLookup::Duplicate;
            }
            found = Some(node);
        }
    }
    match found {
        Some(n) => IdLookup::Found(n),
        None => IdLookup::Missing,
    }
}

/// Verify all `<ds:Signature>` elements in a standalone XML document (e-Gov, e-Tax, MynaPortal, etc.).
pub fn verify_standalone_xml_signatures(xml_bytes: &[u8]) -> Vec<StandaloneXmlSigCheck> {
    let bytes = xml_bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(xml_bytes);
    let Ok(doc) = Document::parse(bytes) else {
        return Vec::new();
    };
    let Some(root) = doc.root_element() else {
        return Vec::new();
    };

    let sigs: Vec<NodeId> = doc
        .descendants(root)
        .into_iter()
        .filter(|&node| {
            doc.is_element(node)
                && doc.local_name(node) == "Signature"
                && doc.namespace(node) == Some(NS_DSIG)
        })
        .collect();

    let mut out = Vec::new();
    for sig in sigs {
        let id = doc.attr(sig, "Id").map(str::to_string);
        let Some(signed_info) = doc.child(sig, "SignedInfo") else {
            out.push(StandaloneXmlSigCheck {
                id,
                signer: None,
                signature_check: Check::Uninspectable(Reason::TargetMissing),
                reference_checks: Vec::new(),
            });
            continue;
        };
        let sig_val_b64 = doc
            .child(sig, "SignatureValue")
            .map(|n| doc.text(n))
            .unwrap_or_default();
        let (signer, _, signature_check, _) = match decode_strict_base64(&sig_val_b64) {
            Some(sig_bytes) => check_signature_value(&doc, sig, signed_info, &sig_bytes),
            None => (None, None, Check::Uninspectable(Reason::BadKey), Vec::new()),
        };

        let mut reference_checks = Vec::new();
        for r in doc.children_named(signed_info, "Reference") {
            let uri = doc.attr(r, "URI").unwrap_or("");
            let dm = doc
                .child(r, "DigestMethod")
                .and_then(|n| doc.attr(n, "Algorithm"))
                .unwrap_or("");
            let dv_b64 = doc
                .child(r, "DigestValue")
                .map(|n| doc.text(n))
                .unwrap_or_default();
            let check = match (digest_hash(dm), decode_strict_base64(&dv_b64)) {
                (None, _) => Check::Unsupported(dm.to_string()),
                (_, None) => Check::Uninspectable(Reason::NotXml),
                (Some(hash), Some(expected)) => {
                    if let Some(target_id) = uri.strip_prefix('#') {
                        match find_element_by_id(&doc, target_id) {
                            IdLookup::Found(target) => {
                                let exclusive = doc
                                    .child(r, "Transforms")
                                    .map(|ts| {
                                        doc.children_named(ts, "Transform").any(|t| {
                                            doc.attr(t, "Algorithm")
                                                .is_some_and(|a| a.contains("xml-exc-c14n"))
                                        })
                                    })
                                    .unwrap_or(false);
                                let canonical = c14n::canonicalize_subtree(&doc, target, exclusive);
                                if hash.digest(&canonical) == expected {
                                    Check::Match
                                } else {
                                    Check::Mismatch
                                }
                            }
                            IdLookup::Duplicate => Check::Mismatch,
                            IdLookup::Missing => Check::Uninspectable(Reason::TargetMissing),
                        }
                    } else if uri.is_empty() {
                        Check::Unsupported("enveloped-empty-uri".to_string())
                    } else {
                        Check::Uninspectable(Reason::External)
                    }
                }
            };
            reference_checks.push((uri.to_string(), check));
        }

        out.push(StandaloneXmlSigCheck {
            id,
            signer,
            signature_check,
            reference_checks,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zip::{EntryMeta, Writer};
    use sha2::{Digest, Sha256};

    fn rels(content: &str) -> String {
        format!("<Relationships xmlns=\"{RELATIONSHIPS_NS}\">{content}</Relationships>")
    }

    fn rel(id: &str, kind: &str, target: &str, mode: &str) -> String {
        format!("<Relationship Id=\"{id}\" Type=\"{kind}\" Target=\"{target}\" {mode}/>")
    }

    fn package(root: &str, origin_rels: Option<&str>) -> Package {
        let mut zip = Writer::new();
        zip.add("[Content_Types].xml", EntryMeta::new(), b"<Types/>").unwrap();
        zip.add("_rels/.rels", EntryMeta::new(), root.as_bytes()).unwrap();
        if let Some(rels_xml) = origin_rels {
            zip.add("_xmlsignatures/origin.sigs", EntryMeta::new(), b"").unwrap();
            zip.add("_xmlsignatures/_rels/origin.sigs.rels", EntryMeta::new(), rels_xml.as_bytes())
                .unwrap();
            zip.add("_xmlsignatures/sig1.xml", EntryMeta::new(), b"<Signature/>")
                .unwrap();
        }
        Package::open(zip.finish().unwrap()).unwrap()
    }

    fn package_with_sig_xml(xml: &str) -> Package {
        let root = rels(&rel("r1", ORIGIN_RELATIONSHIP, "_xmlsignatures/origin.sigs", ""));
        let origin = rels(&rel("r1", SIGNATURE_RELATIONSHIP, "sig1.xml", ""));
        let mut pkg = package(&root, Some(&origin));
        pkg.set_bytes("_xmlsignatures/sig1.xml", xml.as_bytes().to_vec());
        pkg
    }

    #[test]
    fn discovers_referenced_parts_without_claiming_validity() {
        let root = rels(&rel("r1", ORIGIN_RELATIONSHIP, "_xmlsignatures/origin.sigs", ""));
        let origin = rels(&rel("r1", SIGNATURE_RELATIONSHIP, "sig1.xml", ""));
        assert_eq!(signature_parts(&package(&root, Some(&origin))).unwrap(), ["_xmlsignatures/sig1.xml"]);
        assert!(signature_parts(&package(&rels(""), None)).unwrap().is_empty());
    }

    #[test]
    fn malformed_and_external_relationships_are_not_unsigned() {
        let root = rels(&rel("r1", ORIGIN_RELATIONSHIP, "_xmlsignatures/origin.sigs", ""));
        for target in ["../../sig1.xml", "https://example.org/sig1.xml", "missing.xml"] {
            let origin = rels(&rel("r1", SIGNATURE_RELATIONSHIP, target, ""));
            let pkg = package(&root, Some(&origin));
            assert!(signature_parts(&pkg).is_err());
            assert!(has_signature(&pkg));
        }
        let origin = rels(&rel("r1", SIGNATURE_RELATIONSHIP, "sig1.xml", "TargetMode=\"External\""));
        assert!(signature_parts(&package(&root, Some(&origin))).is_err());
        let duplicate = rels(&format!(
            "{}{}",
            rel("r1", ORIGIN_RELATIONSHIP, "_xmlsignatures/origin.sigs", ""),
            rel("r1", ORIGIN_RELATIONSHIP, "_xmlsignatures/origin.sigs", "")
        ));
        assert!(signature_parts(&package(&duplicate, Some(&origin))).is_err());
        assert!(signature_parts(&package("<Relationships/>", None)).is_err());
    }

    #[test]
    fn single_signature_inspection_requires_registration_and_is_independent() {
        let data = include_bytes!("../../tests/fixtures/signatures/synthetic-signed.docx");
        let mut pkg = Package::open(data.as_slice()).unwrap();
        let part = "_xmlsignatures/sig1.xml";
        let report = inspect_part(&pkg, part).unwrap();
        let Inspection::Signed(all) = inspect(&pkg) else {
            panic!("expected Signed")
        };
        assert_eq!(all, vec![report]);
        pkg.set_bytes("_xmlsignatures/sig2.xml", b"not a signature".to_vec());
        assert!(inspect_part(&pkg, "_xmlsignatures/sig2.xml").is_err());
        let rels_part = "_xmlsignatures/_rels/origin.sigs.rels";
        let text = String::from_utf8(pkg.read(rels_part).unwrap()).unwrap();
        let extra = format!("<Relationship Id=\"r2\" Type=\"{SIGNATURE_RELATIONSHIP}\" Target=\"sig2.xml\"/>");
        let changed = text.replace("</Relationships>", &format!("{extra}</Relationships>"));
        assert_ne!(text, changed);
        pkg.set_bytes(rels_part, changed.into_bytes());
        assert_eq!(inspect_part(&pkg, part).unwrap().malformed, None);
        let broken = inspect_part(&pkg, "_xmlsignatures/sig2.xml").unwrap();
        assert_eq!((broken.status, broken.malformed), (Status::Malformed, Some(Malformed::Xml)));
        let Inspection::Signed(all) = inspect(&pkg) else {
            panic!("expected Signed with per-signature Malformed report")
        };
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|r| r.part == part && r.malformed.is_none()));
        assert!(all.iter().any(|r| r.part == "_xmlsignatures/sig2.xml" && r.malformed == Some(Malformed::Xml)));
    }

    #[test]
    fn manifest_digest_comparisons_and_bad_base64_and_wrapping() {
        let mut pkg = package(&rels(""), None);
        pkg.set_bytes("word/document.xml", b"hello".to_vec());
        pkg.set_override("word/document.xml", "application/xml").unwrap();
        let value = crate::base64::encode(&Sha256::digest(b"hello"));
        let object = format!(
            r#"<Object xmlns="{NS_DSIG}" Id="package"><Manifest>
          <Reference URI="/word/document.xml?ContentType=application/xml"><DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><DigestValue>{value}</DigestValue></Reference>
          <Reference URI="/word/missing.xml?ContentType=application/xml"><DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><DigestValue>{value}</DigestValue></Reference>
          <Reference URI="/word/document.xml?ContentType=application/xml"><Transforms/><DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><DigestValue>{value}</DigestValue></Reference>
        </Manifest></Object>"#
        );
        let obj_digest = crate::base64::encode(&Sha256::digest(object.as_bytes()));
        let xml = format!(
            r##"<Signature xmlns="{NS_DSIG}"><SignedInfo><CanonicalizationMethod Algorithm="http://www.w3.org/TR/2001/REC-xml-c14n-20010315"/><SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/><Reference URI="#package" Type="{NS_DSIG}Object"><DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><DigestValue>{obj_digest}</DigestValue></Reference></SignedInfo><SignatureValue>AAAA</SignatureValue>{object}</Signature>"##
        );
        let root_rels = rels(&rel("r1", ORIGIN_RELATIONSHIP, "_xmlsignatures/origin.sigs", ""));
        let origin_rels = rels(&rel("r1", SIGNATURE_RELATIONSHIP, "sig1.xml", ""));
        let mut full = Package::open(pkg.save(Default::default()).unwrap()).unwrap();
        full.set_bytes("_xmlsignatures/origin.sigs", Vec::new());
        full.set_bytes("_xmlsignatures/_rels/origin.sigs.rels", origin_rels.into_bytes());
        full.set_bytes("_rels/.rels", root_rels.into_bytes());
        full.set_bytes("_xmlsignatures/sig1.xml", xml.clone().into_bytes());

        let report = inspect_part(&full, "_xmlsignatures/sig1.xml").unwrap();
        let manifest: Vec<_> = report.references.iter().filter(|r| r.in_manifest).collect();
        assert_eq!(manifest[0].check, Check::Match);
        assert_eq!(manifest[1].check, Check::PartMissing);
        assert!(matches!(manifest[2].check, Check::Unsupported(_)));

        full.set_bytes("word/document.xml", b"changed".to_vec());
        let report2 = inspect_part(&full, "_xmlsignatures/sig1.xml").unwrap();
        let manifest2: Vec<_> = report2.references.iter().filter(|r| r.in_manifest).collect();
        assert_eq!(manifest2[0].check, Check::Mismatch);

        // Non-canonical base64 ("YQ=") and nested element in DigestValue rejected as Malformed.
        for bad_digest in ["YQ=", "YQ==<DigestValue>YQ==</DigestValue>"] {
            let bad_xml = xml.replace(&value, bad_digest);
            full.set_bytes("_xmlsignatures/sig1.xml", bad_xml.into_bytes());
            assert_eq!(
                inspect_part(&full, "_xmlsignatures/sig1.xml").unwrap().malformed,
                Some(Malformed::BadBase64)
            );
        }
        // ID wrapping on Object rejected as Malformed.
        let wrapped = xml.replace("</Signature>", r#"<Object Id="package"/></Signature>"#);
        full.set_bytes("_xmlsignatures/sig1.xml", wrapped.into_bytes());
        assert_eq!(
            inspect_part(&full, "_xmlsignatures/sig1.xml").unwrap().malformed,
            Some(Malformed::BadReference)
        );
    }

    #[test]
    fn relationship_transform_selects_sorts_and_rejects_markup_compatibility() {
        let mut pkg = package(&rels(""), None);
        let rels_xml = format!(
            r#"<r:Relationships xmlns:r="{RELATIONSHIPS_NS}"><r:Relationship Id="z" Type="kind" Target="unused"/><r:Relationship Target="b&amp;c" Type="wanted" Id="b"/><r:Relationship Target="a" Id="a" Type="one" TargetMode="External"/></r:Relationships>"#
        );
        pkg.set_bytes("word/_rels/document.xml.rels", rels_xml.into_bytes());
        let canonical = format!(
            r#"<Relationships xmlns="{RELATIONSHIPS_NS}"><Relationship Id="a" Target="a" TargetMode="External" Type="one"></Relationship><Relationship Id="b" Target="b&amp;c" TargetMode="Internal" Type="wanted"></Relationship></Relationships>"#
        );
        let expected = crate::base64::encode(&Sha256::digest(canonical.as_bytes()));
        let make_xml = |alg: &str| {
            format!(
                r#"<Signature xmlns="{NS_DSIG}" xmlns:p="{OPC_DS}"><Object><Manifest><Reference URI="/word/_rels/document.xml.rels?ContentType=application/vnd.openxmlformats-package.relationships+xml"><Transforms><Transform Algorithm="{alg}"><p:RelationshipReference SourceId="a"/><p:RelationshipsGroupReference SourceType="wanted"/></Transform><Transform Algorithm="http://www.w3.org/TR/2001/REC-xml-c14n-20010315"/></Transforms><DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><DigestValue>{expected}</DigestValue></Reference></Manifest></Object></Signature>"#
            )
        };
        for alg in [RELATIONSHIP_TRANSFORM_2005, RELATIONSHIP_TRANSFORM] {
            let xml = make_xml(alg);
            let doc = Document::parse(xml.as_bytes()).unwrap();
            let root = doc.root_element().unwrap();
            let manifest = doc.descendants(root).into_iter().find(|&n| doc.local_name(n) == "Manifest").unwrap();
            let r = ds_children(&doc, manifest, "Reference")[0];
            let rep = check_manifest_reference(&pkg, &doc, root, r).unwrap();
            assert_eq!(rep.check, Check::Match);
            let Some(RelationshipReference::Filtered(selection)) = &rep.relationship_reference else {
                panic!("expected filtered relationships")
            };
            assert_eq!((selection.selected, selection.unselected), (2, 1));
            assert_eq!(selection.unmatched_id_selectors, 0);
            assert_eq!(selection.unmatched_type_selectors, 0);
        }

        // Markup compatibility rejected -> Unsupported
        pkg.set_bytes(
            "word/_rels/document.xml.rels",
            format!(
                r#"<Relationships xmlns="{RELATIONSHIPS_NS}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="x"/>"#
            )
            .into_bytes(),
        );
        let xml = make_xml(RELATIONSHIP_TRANSFORM_2005);
        let doc = Document::parse(xml.as_bytes()).unwrap();
        let root = doc.root_element().unwrap();
        let manifest = doc.descendants(root).into_iter().find(|&n| doc.local_name(n) == "Manifest").unwrap();
        let r = ds_children(&doc, manifest, "Reference")[0];
        let rep = check_manifest_reference(&pkg, &doc, root, r).unwrap();
        assert!(matches!(rep.check, Check::Unsupported(_)));
        assert_eq!(rep.relationship_reference, Some(RelationshipReference::Unsupported));
    }

    #[test]
    fn rsa_pss_and_parameterized_xml_pss_and_ecdsa_and_legacy_sha1() {
        // 1. RSA-PSS default & parameterized fixtures
        for doc_bytes in [
            include_bytes!("../../tests/fixtures/signatures/rsa-pss-sha256-signed.docx").as_slice(),
            include_bytes!("../../tests/fixtures/signatures/rsa-pss-param-default.docx").as_slice(),
            include_bytes!("../../tests/fixtures/signatures/rsa-pss-param-empty.docx").as_slice(),
            include_bytes!("../../tests/fixtures/signatures/rsa-pss-param-explicit.docx").as_slice(),
        ] {
            let mut pkg = Package::open(doc_bytes.to_vec()).unwrap();
            let r = inspect_part(&pkg, "_xmlsignatures/sig1.xml").unwrap();
            assert_eq!(r.signature_value, Some(Check::Match));
            assert_eq!(r.signature_algorithm, Some(SignatureAlgorithm::RsaPssSha256));
            let xml = String::from_utf8(pkg.read("_xmlsignatures/sig1.xml").unwrap()).unwrap();
            pkg.set_bytes("_xmlsignatures/sig1.xml", xml.replace("#package", "#changed").into_bytes());
            let broken = inspect_part(&pkg, "_xmlsignatures/sig1.xml").unwrap();
            assert_eq!(broken.signature_value, Some(Check::Mismatch));
        }
        // Parameterized salt=16 rejected as Unsupported
        {
            let mut pkg = Package::open(
                include_bytes!("../../tests/fixtures/signatures/rsa-pss-param-explicit.docx").to_vec(),
            )
            .unwrap();
            let xml = String::from_utf8(pkg.read("_xmlsignatures/sig1.xml").unwrap()).unwrap();
            pkg.set_bytes(
                "_xmlsignatures/sig1.xml",
                xml.replace("<pss:SaltLength>32</pss:SaltLength>", "<pss:SaltLength>16</pss:SaltLength>")
                    .into_bytes(),
            );
            let rep = inspect_part(&pkg, "_xmlsignatures/sig1.xml").unwrap();
            assert!(matches!(rep.signature_value, Some(Check::Unsupported(_))));
        }

        // 2. ECDSA P-256 and P-384
        {
            let mut pkg = Package::open(
                include_bytes!("../../tests/fixtures/signatures/ecdsa-p256-signed.docx").to_vec(),
            )
            .unwrap();
            let r = inspect_part(&pkg, "_xmlsignatures/sig1.xml").unwrap();
            assert_eq!(r.signature_value, Some(Check::Match));
            assert_eq!(r.signature_algorithm, Some(SignatureAlgorithm::EcdsaP256));
            let cert = pki::extract_single_embedded_certificate(&pkg, "_xmlsignatures/sig1.xml").unwrap();
            let p384 = include_bytes!("../../tests/fixtures/signatures/ecdsa-p384-cert.der");
            let xml = String::from_utf8(pkg.read("_xmlsignatures/sig1.xml").unwrap()).unwrap();
            pkg.set_bytes(
                "_xmlsignatures/sig1.xml",
                xml.replace(&crate::base64::encode(&cert), &crate::base64::encode(p384)).into_bytes(),
            );
            assert!(matches!(
                inspect_part(&pkg, "_xmlsignatures/sig1.xml").unwrap().signature_value,
                Some(Check::Unsupported(_))
            ));
        }
        {
            let pkg = Package::open(
                include_bytes!("../../tests/fixtures/signatures/p384-signed-synthetic.docx").to_vec(),
            )
            .unwrap();
            let r = inspect_part(&pkg, "_xmlsignatures/sig1.xml").unwrap();
            assert_eq!(r.signature_value, Some(Check::Match));
            assert_eq!(r.signature_algorithm, Some(SignatureAlgorithm::EcdsaP384));
        }

        // 3. Legacy SHA-1 1024-bit
        {
            let pkg = package_with_sig_xml(include_str!("../../tests/fixtures/signatures/rsa-sha1-synthetic.xml"));
            let r = inspect_part(&pkg, "_xmlsignatures/sig1.xml").unwrap();
            assert_eq!(r.signature_value, Some(Check::Match));
            assert_eq!(r.signature_algorithm, Some(SignatureAlgorithm::RsaSha1 { key_bits: 1024 }));
        }
    }

    #[test]
    fn rsa_signature_value_and_synthetic_package_and_inventory() {
        let xml = include_str!("../../tests/fixtures/signatures/rsa-sha256-synthetic.xml");
        let pkg = package_with_sig_xml(xml);
        let r = inspect_part(&pkg, "_xmlsignatures/sig1.xml").unwrap();
        assert_eq!(r.signature_value, Some(Check::Match));
        assert_eq!(r.signature_algorithm, Some(SignatureAlgorithm::RsaSha256));

        let broken = package_with_sig_xml(&xml.replace("#test", "#tampered"));
        assert_eq!(inspect_part(&broken, "_xmlsignatures/sig1.xml").unwrap().signature_value, Some(Check::Mismatch));

        let data = include_bytes!("../../tests/fixtures/signatures/synthetic-signed.docx");
        let mut pkg = Package::open(data.as_slice()).unwrap();
        let report = inspect_part(&pkg, "_xmlsignatures/sig1.xml").unwrap();
        assert_eq!(report.status, Status::Consistent);
        assert_eq!(report.signature_value, Some(Check::Match));
        assert_eq!(report.manifest_inventory.as_ref().unwrap().entries, 6);
        assert_eq!(report.manifest_inventory.as_ref().unwrap().unlisted, 5);
        pkg.set_bytes("word/added.xml", b"changed".to_vec());
        pkg.set_bytes("word/ambiguous%20name.xml", b"data".to_vec());
        let report2 = inspect_part(&pkg, "_xmlsignatures/sig1.xml").unwrap();
        assert_eq!(report2.manifest_inventory.as_ref().unwrap().entries, 8);
        assert_eq!(report2.manifest_inventory.as_ref().unwrap().ambiguous_entries, 1);
    }

    #[test]
    fn xades_signed_properties_detection_and_wrapping_resistance() {
        let mut pkg = package(&rels(""), None);
        let xml = r##"<ds:Signature xmlns:ds="http://www.w3.org/2000/09/xmldsig#" xmlns:xades="http://uri.etsi.org/01903/v1.3.2#" Id="sig"><ds:SignedInfo><ds:Reference URI="#props" Type="http://uri.etsi.org/01903#SignedProperties"><ds:DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><ds:DigestValue>7e71dWswIJxgdZy+9MKRvCSLpkbScCerkeZcd9zSA2I=</ds:DigestValue></ds:Reference></ds:SignedInfo><ds:Object><xades:QualifyingProperties Target="#sig"><xades:SignedProperties Id="props"><xades:SignedSignatureProperties><xades:SigningTime>2026-01-01T00:00:00Z</xades:SigningTime></xades:SignedSignatureProperties></xades:SignedProperties></xades:QualifyingProperties></ds:Object></ds:Signature>"##;
        let doc = Document::parse(xml.as_bytes()).unwrap();
        let root = doc.root_element().unwrap();
        let si = doc.child(root, "SignedInfo").unwrap();
        let r = doc.child(si, "Reference").unwrap();
        let mut bytes_used = 0usize;
        let rep = check_signed_info_reference(&pkg, &doc, root, r, false, None, None, &mut bytes_used).unwrap();
        assert_eq!(rep.check, Check::Match);

        let wrapped = xml
            .replace("<xades:SignedProperties Id=\"props\">", "<xades:Wrapper><xades:SignedProperties Id=\"props\">")
            .replace("</xades:SignedProperties>", "</xades:SignedProperties></xades:Wrapper>");
        let wdoc = Document::parse(wrapped.as_bytes()).unwrap();
        let wroot = wdoc.root_element().unwrap();
        let wsi = wdoc.child(wroot, "SignedInfo").unwrap();
        let wr = wdoc.child(wsi, "Reference").unwrap();
        let mut wbytes = 0usize;
        let wrep = check_signed_info_reference(&pkg, &wdoc, wroot, wr, false, None, None, &mut wbytes).unwrap();
        assert!(matches!(wrep.check, Check::Unsupported(_)));
        let _ = &mut pkg;
    }
}
