// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! PDF/UA (ISO 14289) accessibility metadata & tagged-structure inspection
//! (complementary to [`crate::pdfa`]).

use crate::{CosObj, PdfContainer, Result, xref::decode_stream_bytes_with_limit};

const PDFUA_NS: &str = "http://www.aiim.org/pdfua/ns/id/";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const METADATA_LIMIT: usize = 1024 * 1024;

/// Summary of PDF/UA accessibility indicators found in a PDF document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PdfUaReport {
    /// Document natural language declared on catalog `/Lang` (e.g. `"ja-JP"`).
    pub lang: Option<String>,
    /// Whether catalog `/MarkInfo << /Marked true >>` is set.
    pub marked: bool,
    /// Whether catalog `/StructTreeRoot` is present (Tagged PDF structure tree).
    pub has_struct_tree: bool,
    /// Whether catalog `/ViewerPreferences << /DisplayDocTitle true >>` is set.
    pub display_doc_title: bool,
    /// Whether catalog `/Outlines` (document bookmarks) is present.
    pub has_outlines: bool,
    /// Whether a non-empty document title exists in `/Info /Title` or XMP `dc:title`.
    pub has_title: bool,
    /// Declared `pdfuaid:part` in XMP (e.g. `"1"` for PDF/UA-1, `"2"` for PDF/UA-2).
    pub declared_part: Option<String>,
}

impl PdfUaReport {
    pub fn declared_profile(&self) -> Option<&'static str> {
        match self.declared_part.as_deref() {
            Some("1") => Some("PDF/UA-1"),
            Some("2") => Some("PDF/UA-2"),
            _ => None,
        }
    }

    /// Return human-readable Japanese accessibility gaps against PDF/UA / JIS X 8341-3 baseline.
    pub fn issues(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.marked || !self.has_struct_tree {
            out.push("タグ付き PDF（/MarkInfo /Marked true および /StructTreeRoot）が設定されていません。");
        }
        if self.lang.as_deref().map(str::trim).unwrap_or("").is_empty() {
            out.push("文書言語（カタログ /Lang、例: ja-JP）が設定されていません。");
        }
        if !self.has_title {
            out.push("文書タイトル（/Info /Title または XMP dc:title）が設定されていません。");
        }
        if !self.display_doc_title {
            out.push("タイトルバー表示設定（/ViewerPreferences /DisplayDocTitle true）が未設定です。");
        }
        out
    }

    /// True when core PDF/UA structural & document-level metadata requirements are satisfied.
    pub fn meets_baseline(&self) -> bool {
        self.issues().is_empty()
    }
}

/// Inspect a PDF container for PDF/UA accessibility metadata and tagged structure presence.
pub fn inspect(pdf: &mut PdfContainer) -> Result<PdfUaReport> {
    let (_, catalog) = pdf.catalog()?;
    let mut report = PdfUaReport::default();

    if let Some(lang_obj) = catalog.get(b"Lang")
        && let Ok(CosObj::Str(s)) = pdf.deref(lang_obj)
    {
        let decoded = decode_pdf_string(s.as_bytes());
        if !decoded.trim().is_empty() {
            report.lang = Some(decoded);
        }
    }

    if let Some(mark_obj) = catalog.get(b"MarkInfo")
        && let Ok(CosObj::Dict(d)) = pdf.deref(mark_obj)
        && let Some(CosObj::Bool(true)) = d.get(b"Marked")
    {
        report.marked = true;
    }

    report.has_struct_tree = catalog.get(b"StructTreeRoot").is_some();
    report.has_outlines = catalog.get(b"Outlines").is_some();

    if let Some(vp_obj) = catalog.get(b"ViewerPreferences")
        && let Ok(CosObj::Dict(d)) = pdf.deref(vp_obj)
        && let Some(CosObj::Bool(true)) = d.get(b"DisplayDocTitle")
    {
        report.display_doc_title = true;
    }

    // Check /Info /Title from latest revision trailer
    if let Some(info_ref) = pdf
        .revisions()
        .last()
        .and_then(|rev| rev.trailer.get(b"Info"))
        .cloned()
        && let Ok(CosObj::Dict(info_dict)) = pdf.deref(&info_ref)
        && let Some(title_obj) = info_dict.get(b"Title")
        && let Ok(CosObj::Str(s)) = pdf.deref(title_obj)
        && !decode_pdf_string(s.as_bytes()).trim().is_empty()
    {
        report.has_title = true;
    }

    // Inspect XMP /Metadata for `pdfuaid:part` and `dc:title`
    if let Some(meta_obj) = catalog.get(b"Metadata").cloned()
        && let Ok(CosObj::Stream { dict, data }) = pdf.deref(&meta_obj)
        && let Ok(bytes) = decode_stream_bytes_with_limit(&dict, &data, pdf.raw_bytes(), METADATA_LIMIT)
        && let Ok(xml) = std::str::from_utf8(&bytes)
    {
        parse_pdfua_xmp(xml, &mut report);
    }

    Ok(report)
}

fn decode_pdf_string(raw: &[u8]) -> String {
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let units: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(raw).into_owned()
    }
}

fn parse_pdfua_xmp(xml: &str, report: &mut PdfUaReport) {
    let Ok(doc) = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')) else {
        return;
    };
    for node in doc.descendants() {
        if let Some(part) = node.attribute((PDFUA_NS, "part")) {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                report.declared_part = Some(trimmed.to_string());
            }
        }
        if node.has_tag_name((PDFUA_NS, "part"))
            && let Some(txt) = node.text().map(str::trim).filter(|s| !s.is_empty())
        {
            report.declared_part = Some(txt.to_string());
        }
        if node.has_tag_name((DC_NS, "title")) {
            let has_text = node
                .descendants()
                .any(|d| d.has_tag_name((RDF_NS, "li")) && d.text().is_some_and(|t| !t.trim().is_empty()));
            if has_text {
                report.has_title = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_test_pdf(objects: &[&str], info_obj_num: Option<usize>) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::with_capacity(objects.len());
        for (idx, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", idx + 1).as_bytes());
        }
        let xref_pos = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        let info_entry = info_obj_num
            .map(|n| format!(" /Info {n} 0 R"))
            .unwrap_or_default();
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R{info_entry} >>\nstartxref\n{xref_pos}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    #[test]
    fn inspects_untagged_pdf_and_reports_baseline_gaps() {
        let minimal_pdf = build_test_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>",
            ],
            None,
        );
        let mut container = PdfContainer::from_bytes(minimal_pdf).expect("open pdf");
        let report = inspect(&mut container).expect("inspect pdfua");
        assert!(!report.meets_baseline());
        assert_eq!(report.issues().len(), 4);
    }

    #[test]
    fn inspects_pdfua_compliant_catalog_metadata() {
        let pdf = build_test_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /Lang (ja-JP) /MarkInfo << /Marked true >> /StructTreeRoot 4 0 R /ViewerPreferences << /DisplayDocTitle true >> >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>",
                "<< /Type /StructTreeRoot >>",
                "<< /Title (DS-671.1 Guidebook) >>",
            ],
            Some(5),
        );
        let mut container = PdfContainer::from_bytes(pdf).expect("open tagged pdf");
        let report = inspect(&mut container).expect("inspect pdfua");
        assert_eq!(report.lang.as_deref(), Some("ja-JP"));
        assert!(report.marked);
        assert!(report.has_struct_tree);
        assert!(report.display_doc_title);
        assert!(report.has_title);
        assert!(report.meets_baseline(), "issues: {:?}", report.issues());
    }
}
