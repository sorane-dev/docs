// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Incremental approval signing for ordinary, unsigned PDFs.

use std::fmt::Write as _;
use std::ops::Range;

use sha2::{Digest, Sha256};

use crate::cos::parse_signature_object;
use crate::signature_cms::{self, CmsInspection, CmsSignerStatus};
use crate::{
    CosDict, CosObj, CosString, Error, ObjectId, PdfContainer, Result, SaveMode, XrefEntry,
};

pub use crate::signature_cms::{create_mldsa87_cms, create_pqc_detached_cms, create_rsa_sha256};

const RESERVED_CMS_BYTES: usize = 16 * 1024;
const RANGE_PLACEHOLDER: &[u8] = b"[0 9999999999 9999999999 9999999999]";

fn name(value: &[u8]) -> CosObj {
    CosObj::Name(value.to_vec())
}

fn text(value: &str) -> CosObj {
    let bytes = [0xfe, 0xff]
        .into_iter()
        .chain(value.encode_utf16().flat_map(u16::to_be_bytes))
        .collect();
    CosObj::Str(CosString::Hex(bytes))
}

fn first_page(document: &mut PdfContainer, root: &CosDict) -> Result<(ObjectId, CosDict)> {
    let mut id = root
        .get_ref(b"Pages")
        .ok_or_else(|| Error::new("missing PDF page tree"))?;
    for _ in 0..64 {
        let CosObj::Dict(node) = document.resolve(id)? else {
            return Err(Error::new("invalid PDF page tree node"));
        };
        if node.get_name(b"Type") == Some(b"Page") {
            return Ok((id, node));
        }
        id = node
            .get_array(b"Kids")
            .and_then(|kids| kids.first())
            .and_then(CosObj::as_ref)
            .ok_or_else(|| Error::new("PDF page tree has no first page"))?;
    }
    Err(Error::new("PDF page tree is too deep"))
}

/// Check that the document can be prepared for approval signing before asking for a card.
pub fn check_signing_input(input: &[u8]) -> Result<()> {
    let mut document = PdfContainer::from_bytes(input)?;
    let (_, root) = document.catalog()?;
    check_document_for_signing(&document, &root)?;
    first_page(&mut document, &root).map(|_| ())
}

fn check_document_for_signing(document: &PdfContainer, root: &CosDict) -> Result<()> {
    if document.is_encrypted() || root.get(b"AcroForm").is_some() || root.get(b"Perms").is_some() {
        return Err(Error::new(
            "signing requires an unencrypted PDF without forms or document permissions",
        ));
    }
    Ok(())
}

/// Add an invisible approval signature using a detached CMS returned by `sign`.
/// The callback receives the SHA-256 digest of the PDF's signed byte ranges.
/// The embedded key is checked against the returned signature before output.
pub fn sign_detached(
    input: Vec<u8>,
    signer_name: &str,
    pdf_date: &str,
    sign: impl FnOnce([u8; 32]) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    sign_detached_with_ranges(input, signer_name, pdf_date, |ranges| {
        let mut digest = Sha256::new();
        for part in ranges {
            digest.update(part);
        }
        sign(digest.finalize().into())
    })
}

/// Add an invisible approval signature using a detached CMS returned by `sign`.
/// The callback receives the two signed PDF byte-range slices directly so callers
/// can compute algorithm-appropriate digests (e.g. SHA-512 for ML-DSA-87 CMS).
/// The embedded key is checked against the returned signature before output.
pub fn sign_detached_with_ranges(
    input: Vec<u8>,
    signer_name: &str,
    pdf_date: &str,
    sign: impl FnOnce([&[u8]; 2]) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    let prepared = prepare_approval_signature(input, signer_name, pdf_date)?;
    let cms = sign(prepared.signed_ranges())?;
    prepared.finish(&cms)
}

/// A PDF revision with its signed byte ranges fixed and its CMS slot reserved.
pub struct PreparedApprovalSignature {
    bytes: Vec<u8>,
    contents: Range<usize>,
}

impl PreparedApprovalSignature {
    pub fn signed_ranges(&self) -> [&[u8]; 2] {
        [
            &self.bytes[..self.contents.start],
            &self.bytes[self.contents.end..],
        ]
    }

    /// Insert CMS after verifying that it signs these exact byte ranges.
    pub fn finish(mut self, cms: &[u8]) -> Result<Vec<u8>> {
        if cms.len() > RESERVED_CMS_BYTES {
            return Err(Error::new(
                "CMS signature exceeds the reserved PDF Contents space",
            ));
        }
        check_detached_cms(cms, self.signed_ranges())?;
        let mut encoded = String::with_capacity(cms.len() * 2);
        for byte in cms {
            write!(encoded, "{byte:02X}").expect("writing to a String is infallible");
        }
        let start = self.contents.start + 1;
        self.bytes[start..start + encoded.len()].copy_from_slice(encoded.as_bytes());
        Ok(self.bytes)
    }
}

/// Prepare an incremental approval-signature revision before contacting a signer.
pub fn prepare_approval_signature(
    input: Vec<u8>,
    signer_name: &str,
    pdf_date: &str,
) -> Result<PreparedApprovalSignature> {
    let mut document = PdfContainer::from_bytes(input)?;
    let (root_id, mut root) = document.catalog()?;
    check_document_for_signing(&document, &root)?;
    let (page_id, mut page) = first_page(&mut document, &root)?;
    let mut annotations = match page.get(b"Annots") {
        None => Vec::new(),
        Some(annotations) => match document.deref(annotations)? {
            CosObj::Array(items) => items,
            _ => return Err(Error::new("PDF page annotations are not an array")),
        },
    };

    let mut signature = CosDict::new();
    signature.set(b"Type", name(b"Sig"));
    signature.set(b"Filter", name(b"Adobe.PPKLite"));
    signature.set(b"SubFilter", name(b"adbe.pkcs7.detached"));
    signature.set(b"Name", text(signer_name));
    signature.set(
        b"M",
        CosObj::Str(CosString::Literal(pdf_date.as_bytes().to_vec())),
    );
    signature.set(
        b"ByteRange",
        CosObj::Array(
            [0, 9_999_999_999, 9_999_999_999, 9_999_999_999]
                .map(CosObj::Int)
                .to_vec(),
        ),
    );
    signature.set(
        b"Contents",
        CosObj::Str(CosString::Hex(vec![0; RESERVED_CMS_BYTES])),
    );
    let signature_id = document.alloc_object(CosObj::Dict(signature));

    let mut widget = CosDict::new();
    widget.set(b"Type", name(b"Annot"));
    widget.set(b"Subtype", name(b"Widget"));
    widget.set(b"FT", name(b"Sig"));
    widget.set(b"T", text("Signature"));
    widget.set(b"Rect", CosObj::Array(vec![CosObj::Int(0); 4]));
    widget.set(b"F", CosObj::Int(2));
    widget.set(b"P", CosObj::Ref(page_id));
    widget.set(b"V", CosObj::Ref(signature_id));
    let widget_id = document.alloc_object(CosObj::Dict(widget));

    let mut form = CosDict::new();
    form.set(b"Fields", CosObj::Array(vec![CosObj::Ref(widget_id)]));
    form.set(b"SigFlags", CosObj::Int(3));
    root.set(
        b"AcroForm",
        CosObj::Ref(document.alloc_object(CosObj::Dict(form))),
    );
    annotations.push(CosObj::Ref(widget_id));
    page.set(b"Annots", CosObj::Array(annotations));
    document.set_object(root_id, CosObj::Dict(root));
    document.set_object(page_id, CosObj::Dict(page));
    let mut bytes = document.save(SaveMode::Incremental)?;

    let serialized = PdfContainer::from_bytes(bytes.as_slice())?;
    let Some(XrefEntry::InUse { offset, .. }) = serialized
        .revisions()
        .last()
        .and_then(|revision| revision.entries.get(&signature_id.num))
    else {
        return Err(Error::new("new signature does not have an xref offset"));
    };
    let (_, _, contents) = parse_signature_object(&bytes, *offset)?;
    let contents =
        contents.ok_or_else(|| Error::new("new signature does not have a Contents span"))?;
    if contents.len() != RESERVED_CMS_BYTES * 2 + 2 {
        return Err(Error::new("unexpected PDF Contents placeholder size"));
    }
    let range_pos = bytes[*offset..contents.start]
        .windows(RANGE_PLACEHOLDER.len())
        .position(|part| part == RANGE_PLACEHOLDER)
        .map(|pos| pos + *offset)
        .ok_or_else(|| Error::new("missing PDF ByteRange placeholder"))?;
    let range = format!(
        "[0 {:010} {:010} {:010}]",
        contents.start,
        contents.end,
        bytes.len() - contents.end
    );
    if range.len() != RANGE_PLACEHOLDER.len() {
        return Err(Error::new("PDF is too large for the signature byte range"));
    }
    bytes[range_pos..range_pos + range.len()].copy_from_slice(range.as_bytes());

    Ok(PreparedApprovalSignature { bytes, contents })
}

/// Check a detached CMS against the supplied content and embedded signer key.
pub fn check_detached_cms(cms: &[u8], content: [&[u8]; 2]) -> Result<()> {
    let dss = crate::signature_evidence::Dss::default();
    let policy = crate::signature_evidence::ValidationPolicy {
        roots: &[],
        reference: None,
        dss: &dss,
    };
    if !matches!(signature_cms::inspect(cms, content, &policy, None, false),
        CmsInspection::Signers(signers) if signers.len() == 1 && signers[0].status == CmsSignerStatus::MatchesEmbeddedKey)
    {
        return Err(Error::new(
            "CMS signature does not match the content and embedded key",
        ));
    }
    Ok(())
}

/// Verify a signed copy produced by the approval-signing workflow against its
/// exact original. Authentication and certificate revocation are separate.
pub fn verify_approval_copy(original: &[u8], candidate: &[u8]) -> Result<()> {
    use crate::signature::{ByteRangeStatus, SubFilter, inspect_signatures};

    let mismatch = || Error::new("This PDF is not the expected signed approval copy");
    if candidate.len() <= original.len() || !candidate.starts_with(original) {
        return Err(mismatch());
    }
    let mut document = PdfContainer::from_bytes(candidate)?;
    let records = inspect_signatures(&mut document)?;
    let [record] = records.as_slice() else {
        return Err(mismatch());
    };
    if record.status != ByteRangeStatus::CoversWholeFile
        || record.sub_filter != Some(SubFilter::AdbePkcs7Detached)
    {
        return Err(mismatch());
    }
    let signer = record.signer_name.as_deref().ok_or_else(mismatch)?;
    let CosObj::Dict(signature) = document.resolve(record.sig_obj)? else {
        return Err(mismatch());
    };
    let Some(CosObj::Str(date)) = signature.get(b"M") else {
        return Err(mismatch());
    };
    let date = std::str::from_utf8(date.as_bytes()).map_err(|_| mismatch())?;
    let canonical =
        prepare_approval_signature(original.to_vec(), signer, date)?.finish(&record.cms_bytes)?;
    if canonical != candidate {
        return Err(mismatch());
    }
    Ok(())
}
