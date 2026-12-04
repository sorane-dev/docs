// SPDX-License-Identifier: AGPL-3.0-only
//! Inventory of PDF-embedded PKI documents, independent of signature validation.

use crate::{
    PdfContainer,
    cos::{CosDict, CosObj},
    xref::decode_stream_bytes_with_limit,
};

const MAX_DOCUMENTS: usize = 24;
const MAX_DECODED_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct DssDocuments {
    pub documents: Vec<DssDocument>,
    pub incomplete: bool,
}

#[derive(Debug)]
pub struct DssDocument {
    pub source: String,
    pub extension: &'static str,
    pub bytes: Vec<u8>,
}

pub fn read_dss_documents(pdf: &mut PdfContainer) -> DssDocuments {
    let mut result = DssDocuments::default();
    let Ok((_, catalog)) = pdf.catalog() else {
        return result;
    };
    let Some(dss) = catalog.get(b"DSS") else {
        return result;
    };
    let Ok(CosObj::Dict(dict)) = pdf.deref(dss) else {
        result.incomplete = true;
        return result;
    };
    let mut remaining = MAX_DECODED_BYTES;
    read_arrays(pdf, &dict, "PDF /DSS", false, &mut remaining, &mut result);
    if let Some(vri) = dict.get(b"VRI") {
        match pdf.deref(vri) {
            Ok(CosObj::Dict(entries)) => {
                result.incomplete |= entries.entries().len() > MAX_DOCUMENTS;
                for (key, entry) in entries.entries().iter().take(MAX_DOCUMENTS) {
                    if result.documents.len() == MAX_DOCUMENTS || remaining == 0 {
                        result.incomplete = true;
                        break;
                    }
                    let Ok(CosObj::Dict(info)) = pdf.deref(entry) else {
                        result.incomplete = true;
                        continue;
                    };
                    let key: String = String::from_utf8_lossy(key).chars().take(80).collect();
                    read_arrays(
                        pdf,
                        &info,
                        &format!("PDF /DSS /VRI /{key}"),
                        true,
                        &mut remaining,
                        &mut result,
                    );
                }
            }
            _ => result.incomplete = true,
        }
    }
    result
}

fn read_arrays(
    pdf: &mut PdfContainer,
    dict: &CosDict,
    origin: &str,
    vri: bool,
    remaining: &mut usize,
    result: &mut DssDocuments,
) {
    let keys = if vri {
        [("Cert", "cer"), ("CRL", "crl"), ("OCSP", "ors")]
    } else {
        [("Certs", "cer"), ("CRLs", "crl"), ("OCSPs", "ors")]
    };
    for (key, extension) in keys {
        let Some(array) = dict.get(key.as_bytes()) else {
            continue;
        };
        let Ok(CosObj::Array(items)) = pdf.deref(array) else {
            result.incomplete = true;
            continue;
        };
        result.incomplete |= items.len() > MAX_DOCUMENTS;
        for (index, item) in items.iter().take(MAX_DOCUMENTS).enumerate() {
            if result.documents.len() == MAX_DOCUMENTS || *remaining == 0 {
                result.incomplete = true;
                return;
            }
            let Ok(CosObj::Stream { dict, data }) = pdf.deref(item) else {
                result.incomplete = true;
                continue;
            };
            match decode_stream_bytes_with_limit(&dict, &data, pdf.raw_bytes(), *remaining) {
                Ok(bytes) if !bytes.is_empty() => {
                    *remaining -= bytes.len();
                    result.documents.push(DssDocument {
                        source: format!("{origin} /{key}[{index}]"),
                        extension,
                        bytes,
                    });
                }
                _ => result.incomplete = true,
            }
        }
    }
}

/// Follow the PDF attachment references and return only XML streams for the
/// format layer to recognize as a trust list.
pub fn read_trust_list_attachments(pdf: &mut PdfContainer) -> DssDocuments {
    let mut result = DssDocuments::default();
    let Ok((_, catalog)) = pdf.catalog() else {
        return result;
    };
    let mut remaining = MAX_DECODED_BYTES;
    let mut candidates = Vec::new();
    if let Some(names) = catalog.get(b"Names")
        && let Ok(CosObj::Dict(names)) = pdf.deref(names)
        && let Some(embedded) = names.get(b"EmbeddedFiles")
    {
        let mut pending = vec![embedded.clone()];
        let mut seen = std::collections::HashSet::new();
        for _ in 0..MAX_DOCUMENTS {
            let Some(branch) = pending.pop() else { break };
            if branch.as_ref().is_some_and(|id| !seen.insert(id)) {
                continue;
            }
            let Ok(CosObj::Dict(branch)) = pdf.deref(&branch) else {
                result.incomplete = true;
                continue;
            };
            if let Some(entries) = branch.get_array(b"Names") {
                result.incomplete |= entries.len() % 2 != 0 || entries.len() > 2 * MAX_DOCUMENTS;
                candidates.extend(
                    entries
                        .chunks_exact(2)
                        .take(MAX_DOCUMENTS)
                        .map(|pair| pair[1].clone()),
                );
            }
            if let Some(children) = branch.get_array(b"Kids") {
                result.incomplete |= children.len() > MAX_DOCUMENTS;
                pending.extend(children.iter().take(MAX_DOCUMENTS).rev().cloned());
            }
        }
        result.incomplete |= !pending.is_empty();
    }
    if let Some(attachments) = catalog.get(b"AF")
        && let Ok(CosObj::Array(attachments)) = pdf.deref(attachments)
    {
        result.incomplete |= attachments.len() > MAX_DOCUMENTS;
        candidates.extend(attachments.into_iter().take(MAX_DOCUMENTS));
    }
    result.incomplete |= candidates.len() > MAX_DOCUMENTS;
    let mut streams = std::collections::HashSet::new();
    for (index, spec) in candidates.iter().take(MAX_DOCUMENTS).enumerate() {
        let Ok(CosObj::Dict(spec)) = pdf.deref(spec) else {
            continue;
        };
        let Some(embedded) = spec.get(b"EF") else {
            continue;
        };
        let Ok(CosObj::Dict(embedded)) = pdf.deref(embedded) else {
            continue;
        };
        let Some(stream) = embedded.get(b"UF").or_else(|| embedded.get(b"F")) else {
            continue;
        };
        if stream.as_ref().is_some_and(|id| !streams.insert(id)) {
            continue;
        }
        let Ok(CosObj::Stream { dict, data }) = pdf.deref(stream) else {
            continue;
        };
        let xml_subtype = dict.get_name(b"Subtype").is_some_and(|mime| {
            mime.eq_ignore_ascii_case(b"text/xml") || mime.eq_ignore_ascii_case(b"application/xml")
        });
        let xml_name = [b"UF".as_slice(), b"F"].iter().any(|key| {
            matches!(spec.get(key), Some(CosObj::Str(name))
                if name.to_text_lossy().to_ascii_lowercase().ends_with(".xml"))
        });
        if !xml_subtype && !xml_name {
            continue;
        }
        match decode_stream_bytes_with_limit(&dict, &data, pdf.raw_bytes(), remaining) {
            Ok(bytes) if !bytes.is_empty() => {
                remaining -= bytes.len();
                result.documents.push(DssDocument {
                    source: format!("PDF attachment {}", index + 1),
                    extension: "xml",
                    bytes,
                });
            }
            _ => result.incomplete = true,
        }
    }
    result
}
