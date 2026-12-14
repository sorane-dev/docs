// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Prepare and finish an OPC package signature using an external RSA signer.

use std::collections::HashSet;
use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use crate::base64::encode;
use crate::package::{CONTENT_TYPES, SaveOptions, relationships_part};
use crate::signature::{
    Check, ContentTypeCheck, Status, c14n, canonicalize_relationship_transform, has_signature, inspect_part,
    pki::extract_single_embedded_certificate, signature_parts,
};
use crate::{Error, Package};

const DS: &str = "http://www.w3.org/2000/09/xmldsig#";
const C14N: &str = "http://www.w3.org/TR/2001/REC-xml-c14n-20010315";
const OPC: &str = "http://schemas.openxmlformats.org/package/2006/digital-signature";
const SHA256_URI: &str = "http://www.w3.org/2001/04/xmlenc#sha256";
const ORIGIN: &str = "_xmlsignatures/origin.sigs";
const SIGNATURE: &str = "_xmlsignatures/sig1.xml";
const SIGNATURE_ID: &str = "idPackageSignature";
const ORIGIN_REL: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/origin";
const SIGNATURE_REL: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/signature";
const MAX_BYTES: usize = 256 * 1024 * 1024;
const MAX_PARTS: usize = 8192;

pub struct PreparedPackageSignature {
    package: Package,
    signed_info: String,
    objects: String,
    digest: [u8; 32],
}

impl PreparedPackageSignature {
    /// SHA-256 of canonical `SignedInfo`, for RSA PKCS#1 v1.5.
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub fn finish(mut self, certificate_der: &[u8], signature: &[u8]) -> Result<Vec<u8>, Error> {
        if certificate_der.len() > 8192 || signature.len() > 1024 {
            return Err(Error::new(
                "Package signing certificate or signature is too large",
            ));
        }
        let xml = signature_xml(&format!(
            "{}<SignatureValue>{}</SignatureValue><KeyInfo><X509Data><X509Certificate>{}</X509Certificate></X509Data></KeyInfo>{}",
            self.signed_info,
            encode(signature),
            encode(certificate_der),
            self.objects,
        ));
        self.package.set_bytes(SIGNATURE, xml.into_bytes());
        let report = inspect_part(&self.package, SIGNATURE).map_err(|e| Error::new(e.to_string()))?;
        if report.status != Status::Consistent
            || report.signature_value != Some(Check::Match)
            || report.references.iter().any(|reference| {
                reference.check != Check::Match
                    || reference
                        .content_type
                        .is_some_and(|ct| ct != ContentTypeCheck::Matches)
            })
        {
            return Err(Error::new(
                "The signature does not cover the prepared package",
            ));
        }
        self.package.save(SaveOptions::default())
    }
}

/// Sign the original parts and their relationships in an unsigned package.
/// Relationship references use the OPC transform and list the original IDs.
pub fn prepare_package_signature(
    mut package: Package,
    utc_time: &str,
) -> Result<PreparedPackageSignature, Error> {
    if !valid_utc_time(utc_time) {
        return Err(Error::new(
            "Expected a UTC timestamp such as 2026-12-11T00:00:00Z",
        ));
    }
    if has_signature(&package)
        || package.names().any(|name| {
            name.split('/')
                .next()
                .is_some_and(|root| root.eq_ignore_ascii_case("_xmlsignatures"))
        })
    {
        return Err(Error::new(
            "The package already contains digital signature data",
        ));
    }
    let root_relationships = package.relationships("")?;
    let main = root_relationships
        .iter()
        .filter(|relationship| {
            matches!(
                relationship.kind.as_str(),
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"
                    | "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
            )
        })
        .collect::<Vec<_>>();
    let [main] = main.as_slice() else {
        return Err(Error::new("Expected one main Office document part"));
    };
    if !main
        .target_part("")
        .is_some_and(|part| package.contains(&part))
    {
        return Err(Error::new("The main Office document part is missing"));
    }

    package.set_bytes(ORIGIN, Vec::new());
    package.set_override(
        ORIGIN,
        "application/vnd.openxmlformats-package.digital-signature-origin",
    )?;
    package.add_relationship("", ORIGIN_REL, ORIGIN, false)?;
    package.add_relationship(ORIGIN, SIGNATURE_REL, "sig1.xml", false)?;
    package.set_override(
        SIGNATURE,
        "application/vnd.openxmlformats-package.digital-signature-xmlsignature+xml",
    )?;

    let mut manifest = String::new();
    let origin_relationships = relationships_part(ORIGIN);
    let mut names = HashSet::new();
    let mut total_bytes = 0usize;
    let types = package.xml_view(CONTENT_TYPES)?;
    for part in package.names().filter(|part| {
        *part != CONTENT_TYPES
            && *part != ORIGIN
            && *part != origin_relationships
            && !part.ends_with('/')
    }) {
        if names.len() >= MAX_PARTS
            || !names.insert(part.to_ascii_lowercase())
            || !part.split('/').all(|segment| {
                !matches!(segment, "" | "." | "..")
                    && segment
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte))
            })
        {
            return Err(Error::new(
                "Unsupported or ambiguous signed package part name",
            ));
        }
        total_bytes = total_bytes
            .checked_add(package.part_size(part)?)
            .filter(|size| *size <= MAX_BYTES)
            .ok_or_else(|| Error::new("The expanded package is too large to sign"))?;
        let content_type = Package::declared_content_type(&types, part)
            .filter(|value| {
                value.len() <= 255
                    && !value.is_empty()
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-.+/".contains(&byte))
            })
            .ok_or_else(|| Error::new("Unsupported or missing package content type"))?;
        // Office validators can treat core properties as package metadata.
        if content_type == "application/vnd.openxmlformats-package.core-properties+xml" {
            continue;
        }
        let (transforms, bytes) =
            if content_type == "application/vnd.openxmlformats-package.relationships+xml" {
                relationship_manifest_part(&package, part)?
            } else {
                (String::new(), package.read(part)?)
            };
        let digest = encode(&Sha256::digest(bytes));
        write!(manifest, r#"<Reference URI="/{part}?ContentType={content_type}">{transforms}<DigestMethod Algorithm="{SHA256_URI}"/><DigestValue>{digest}</DigestValue></Reference>"#)
            .expect("writing into String");
    }
    drop(types);
    let package_object = format!(
        r##"<Object Id="idPackageObject"><Manifest>{manifest}</Manifest><SignatureProperties><SignatureProperty Id="idSignatureTime" Target="#{SIGNATURE_ID}"><SignatureTime xmlns="{OPC}"><Format>YYYY-MM-DDThh:mm:ssTZD</Format><Value>{utc_time}</Value></SignatureTime></SignatureProperty></SignatureProperties></Object>"##
    );
    let office_object = format!(
        r##"<Object Id="idOfficeObject"><SignatureProperties><SignatureProperty Id="idOfficeV1Details" Target="#{SIGNATURE_ID}"><SignatureInfoV1 xmlns="http://schemas.microsoft.com/office/2006/digsig"><ManifestHashAlgorithm>{SHA256_URI}</ManifestHashAlgorithm></SignatureInfoV1></SignatureProperty></SignatureProperties></Object>"##
    );
    let package_digest = encode(&canonical_digest(&package_object)?);
    let office_digest = encode(&canonical_digest(&office_object)?);
    let signed_info = format!(
        r##"<SignedInfo><CanonicalizationMethod Algorithm="{C14N}"/><SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/><Reference URI="#idPackageObject" Type="{DS}Object"><DigestMethod Algorithm="{SHA256_URI}"/><DigestValue>{package_digest}</DigestValue></Reference><Reference URI="#idOfficeObject" Type="{DS}Object"><DigestMethod Algorithm="{SHA256_URI}"/><DigestValue>{office_digest}</DigestValue></Reference></SignedInfo>"##
    );
    let digest = canonical_digest(&signed_info)?;
    Ok(PreparedPackageSignature {
        package,
        signed_info,
        objects: package_object + &office_object,
        digest,
    })
}

fn relationship_manifest_part(package: &Package, part: &str) -> Result<(String, Vec<u8>), Error> {
    const REL_TRANSFORM: &str =
        "http://schemas.openxmlformats.org/package/2006/RelationshipTransform";

    let relationships = package.xml_view(part)?;
    let root = relationships
        .root_element()
        .ok_or_else(|| Error::new("Missing relationships element"))?;
    let mut selectors = String::new();
    for relation in relationships.elements(root) {
        if relationships.attr(relation, "Type") == Some(ORIGIN_REL) && part == "_rels/.rels" {
            continue;
        }
        let id = relationships
            .attr(relation, "Id")
            .ok_or_else(|| Error::new("Missing relationship ID"))?;
        write!(
            selectors,
            r#"<RelationshipReference xmlns="{OPC}" SourceId=""#
        )
        .expect("writing into String");
        c14n::escape_attribute(id, &mut selectors);
        selectors.push_str("\"/>");
    }
    if selectors.is_empty() {
        // An empty relationships part has no relationships to filter.
        // Use compact XML so raw-part consumers and the XML-aware Office
        // validators compare the same byte stream.
        let bytes = package.read(part)?;
        if bytes.iter().any(|byte| matches!(*byte, b'\r' | b'\n')) {
            return Err(Error::new("Empty relationships part contains line breaks"));
        }
        return Ok((String::new(), bytes));
    }
    let transforms = format!(
        r#"<Transforms xmlns="{DS}"><Transform Algorithm="{REL_TRANSFORM}">{selectors}</Transform><Transform Algorithm="{C14N}"/></Transforms>"#,
    );
    let doc = crate::XmlDocument::parse(transforms.as_bytes())
        .map_err(|error| Error::new(error.to_string()))?;
    let root = doc
        .root_element()
        .ok_or_else(|| Error::new("Missing relationship transform"))?;
    let (transformed, _, _) = canonicalize_relationship_transform(package, part, &doc, root)?
        .ok_or_else(|| Error::new("Unsupported package relationship markup"))?;
    Ok((transforms, transformed))
}

/// Verify that a returned signed package is the approval copy of the original.
/// Return a package reconstructed from the original and the verified signature.
pub fn verify_package_signature_copy(
    original: Package,
    returned: Package,
) -> Result<Vec<u8>, Error> {
    let mismatch = || Error::new("This Office file is not the expected signed approval copy");
    let max_xml_bytes = 8 * 1024 * 1024;
    if returned.part_size("_rels/.rels")? > max_xml_bytes
        || returned.part_size(&relationships_part(ORIGIN))? > max_xml_bytes
        || returned.part_size(SIGNATURE)? > max_xml_bytes
        || signature_parts(&returned).ok().as_deref() != Some(&[SIGNATURE.to_string()][..])
    {
        return Err(mismatch());
    }
    let signature_xml = returned.read(SIGNATURE)?;
    let doc = crate::XmlDocument::parse(&signature_xml).map_err(|_| mismatch())?;
    let root = doc.root_element().ok_or_else(mismatch)?;
    let times: Vec<_> = doc
        .descendants(root)
        .into_iter()
        .filter(|&node| {
            doc.is_element(node)
                && doc.namespace(node) == Some(OPC)
                && doc.local_name(node) == "Value"
        })
        .collect();
    if times.len() != 1 || doc.elements(times[0]).next().is_some() {
        return Err(mismatch());
    }
    let time = doc.text(times[0]);
    let values: Vec<_> = doc
        .elements(root)
        .filter(|&node| doc.namespace(node) == Some(DS) && doc.local_name(node) == "SignatureValue")
        .collect();
    if values.len() != 1 || doc.elements(values[0]).next().is_some() {
        return Err(mismatch());
    }
    let signature = crate::base64::decode(&doc.text(values[0])).ok_or_else(mismatch)?;
    let certificate = extract_single_embedded_certificate(&returned, SIGNATURE)?;
    let canonical = prepare_package_signature(original, &time)?.finish(&certificate, &signature)?;
    let canonical_package = Package::open(canonical.as_slice())?;
    if returned.names().count() != canonical_package.names().count() {
        return Err(mismatch());
    }
    for part in canonical_package.names() {
        if canonical_package.part_size(part)? != returned.part_size(part)?
            || canonical_package.read(part)? != returned.read(part)?
        {
            return Err(mismatch());
        }
    }
    Ok(canonical)
}

fn signature_xml(body: &str) -> String {
    format!(r#"<Signature xmlns="{DS}" Id="{SIGNATURE_ID}">{body}</Signature>"#)
}

fn canonical_digest(body: &str) -> Result<[u8; 32], Error> {
    // Canonicalize in the same namespace context used by the final Signature.
    let xml = signature_xml(body);
    let doc = crate::XmlDocument::parse(xml.as_bytes())
        .map_err(|_| Error::new("Invalid signature XML"))?;
    let root = doc
        .root_element()
        .ok_or_else(|| Error::new("Missing signature root"))?;
    let element = doc
        .elements(root)
        .next()
        .ok_or_else(|| Error::new("Missing signature element"))?;
    Ok(Sha256::digest(c14n::canonicalize_subtree(&doc, element, false)).into())
}

fn valid_utc_time(time: &str) -> bool {
    time.len() == 20
        && time.bytes().enumerate().all(|(i, byte)| match i {
            4 | 7 => byte == b'-',
            10 => byte == b'T',
            13 | 16 => byte == b':',
            19 => byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
}
