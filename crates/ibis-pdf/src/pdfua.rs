// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! PDF/UA (ISO 14289) accessibility metadata & tagged-structure inspection
//! (complementary to [`crate::pdfa`]).

use crate::{CosDict, CosObj, CosString, PdfContainer, Result, StreamData, xref::decode_stream_bytes_with_limit};

const PDFUA_NS: &str = "http://www.aiim.org/pdfua/ns/id/";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const METADATA_LIMIT: usize = 1024 * 1024;

/// Options for [`stamp_metadata`] when writing PDF/UA accessibility metadata onto a PDF.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfUaStampOptions {
    /// Document title written to XMP `dc:title` (WCAG 2.4.2 / PDF/UA §7.1).
    pub title: String,
    /// BCP 47 document natural language written to catalog `/Lang` (e.g. `"ja-JP"`, `"en-US"`).
    pub lang: String,
    /// PDF/UA part identifier in XMP `pdfuaid:part` (default `"1"` for PDF/UA-1).
    pub pdfua_part: String,
    /// When `true`, creates a minimal `/StructTreeRoot` (with a root `/Document` structure element)
    /// and `/MarkInfo << /Marked true >>` if not already present.
    pub ensure_struct_tree: bool,
}

impl Default for PdfUaStampOptions {
    fn default() -> Self {
        Self {
            title: String::new(),
            lang: "ja-JP".to_string(),
            pdfua_part: "1".to_string(),
            ensure_struct_tree: true,
        }
    }
}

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
    /// Whether `/StructTreeRoot` includes a `/ParentTree` mapping MCIDs back to structure elements.
    pub has_parent_tree: bool,
    /// Distinct structure element roles (`/S`) present under `/StructTreeRoot`.
    pub struct_roles: Vec<String>,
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

    /// True when page-level Tagged PDF/UA-1 requirements are satisfied (`/ParentTree`,
    /// `pdfuaid:part == "1"`, baseline metadata, and content structure roles beyond root `Document`).
    pub fn meets_tagged_pdfua(&self) -> bool {
        self.meets_baseline()
            && self.declared_part.as_deref() == Some("1")
            && self.has_parent_tree
            && self.struct_roles.iter().any(|role| role != "Document")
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

    if let Some(struct_ref) = catalog.get(b"StructTreeRoot").cloned() {
        report.has_struct_tree = true;
        if let Ok(CosObj::Dict(root_dict)) = pdf.deref(&struct_ref) {
            report.has_parent_tree = root_dict.get(b"ParentTree").is_some();
            const MAX_STRUCT_VISITS: usize = 4096;
            let mut stack: Vec<CosObj> = Vec::new();
            if let Some(k) = root_dict.get(b"K") {
                stack.push(k.clone());
            }
            let mut visited = std::collections::HashSet::new();
            let mut dict_visits = 0usize;
            while let Some(obj) = stack.pop() {
                match obj {
                    CosObj::Ref(id) => {
                        if visited.insert(id) && dict_visits < MAX_STRUCT_VISITS {
                            if let Ok(resolved) = pdf.deref(&CosObj::Ref(id)) {
                                stack.push(resolved);
                            }
                        }
                    }
                    CosObj::Array(items) => {
                        for item in items.into_iter().rev() {
                            stack.push(item);
                        }
                    }
                    CosObj::Dict(d) => {
                        dict_visits += 1;
                        if dict_visits > MAX_STRUCT_VISITS {
                            break;
                        }
                        let is_content_ref = matches!(
                            d.get(b"Type"),
                            Some(CosObj::Name(t)) if t == b"MCR" || t == b"OBJR"
                        );
                        if is_content_ref {
                            continue;
                        }
                        if let Some(CosObj::Name(role_bytes)) = d.get(b"S") {
                            let role = String::from_utf8_lossy(role_bytes).into_owned();
                            if !role.is_empty() && !report.struct_roles.contains(&role) {
                                report.struct_roles.push(role);
                            }
                        }
                        if let Some(k) = d.get(b"K") {
                            stack.push(k.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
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

/// Stamp PDF/UA-1 / PDF/UA-2 catalog metadata (`/Lang`, `/ViewerPreferences /DisplayDocTitle`,
/// `/MarkInfo /Marked`, optional root `/StructTreeRoot`, and XMP `/Metadata` with `pdfuaid:part`
/// and `dc:title`) onto a [`PdfContainer`].
///
/// Persist the changes via `pdf.save(SaveMode::Incremental)`.
pub fn stamp_metadata(pdf: &mut PdfContainer, opts: &PdfUaStampOptions) -> Result<PdfUaReport> {
    let (catalog_id, mut catalog) = pdf.catalog()?;

    if !opts.lang.trim().is_empty() {
        catalog.set(
            b"Lang",
            CosObj::Str(CosString::Literal(opts.lang.trim().as_bytes().to_vec())),
        );
    }

    let mut vp = match catalog.get(b"ViewerPreferences") {
        Some(obj) => match pdf.deref(obj) {
            Ok(CosObj::Dict(d)) => d,
            _ => CosDict::new(),
        },
        None => CosDict::new(),
    };
    vp.set(b"DisplayDocTitle", CosObj::Bool(true));
    catalog.set(b"ViewerPreferences", CosObj::Dict(vp));

    if opts.ensure_struct_tree || catalog.get(b"StructTreeRoot").is_some() {
        let mut mark_info = match catalog.get(b"MarkInfo") {
            Some(obj) => match pdf.deref(obj) {
                Ok(CosObj::Dict(d)) => d,
                _ => CosDict::new(),
            },
            None => CosDict::new(),
        };
        mark_info.set(b"Marked", CosObj::Bool(true));
        catalog.set(b"MarkInfo", CosObj::Dict(mark_info));
    }

    if opts.ensure_struct_tree && catalog.get(b"StructTreeRoot").is_none() {
        let mut root_dict = CosDict::new();
        root_dict.set(b"Type", CosObj::Name(b"StructTreeRoot".to_vec()));
        let root_id = pdf.alloc_object(CosObj::Dict(root_dict));

        let mut doc_elem = CosDict::new();
        doc_elem.set(b"Type", CosObj::Name(b"StructElem".to_vec()));
        doc_elem.set(b"S", CosObj::Name(b"Document".to_vec()));
        doc_elem.set(b"P", CosObj::Ref(root_id));
        let doc_elem_id = pdf.alloc_object(CosObj::Dict(doc_elem));

        let mut updated_root = CosDict::new();
        updated_root.set(b"Type", CosObj::Name(b"StructTreeRoot".to_vec()));
        updated_root.set(b"K", CosObj::Array(vec![CosObj::Ref(doc_elem_id)]));
        pdf.set_object(root_id, CosObj::Dict(updated_root));

        catalog.set(b"StructTreeRoot", CosObj::Ref(root_id));
    }

    let xmp_xml = build_pdfua_xmp(
        opts.title.trim(),
        opts.lang.trim(),
        if opts.pdfua_part.trim().is_empty() {
            "1"
        } else {
            opts.pdfua_part.trim()
        },
    );
    let xmp_bytes = xmp_xml.into_bytes();
    let mut meta_dict = CosDict::new();
    meta_dict.set(b"Type", CosObj::Name(b"Metadata".to_vec()));
    meta_dict.set(b"Subtype", CosObj::Name(b"XML".to_vec()));
    meta_dict.set(b"Length", CosObj::Int(xmp_bytes.len() as i64));
    let meta_id = pdf.alloc_object(CosObj::Stream {
        dict: meta_dict,
        data: StreamData::Owned {
            bytes: xmp_bytes,
            encoded: false,
        },
    });
    catalog.set(b"Metadata", CosObj::Ref(meta_id));

    pdf.set_object(catalog_id, CosObj::Dict(catalog));
    inspect(pdf)
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn build_pdfua_xmp(title: &str, lang: &str, part: &str) -> String {
    let title_xml = if title.is_empty() {
        String::new()
    } else {
        format!(
            "      <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>\n",
            escape_xml(title)
        )
    };
    let lang_xml = if lang.is_empty() {
        String::new()
    } else {
        format!(
            "      <dc:language><rdf:Bag><rdf:li>{}</rdf:li></rdf:Bag></dc:language>\n",
            escape_xml(lang)
        )
    };
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
  <rdf:RDF xmlns:rdf=\"{RDF_NS}\">\n\
    <rdf:Description rdf:about=\"\" xmlns:dc=\"{DC_NS}\" xmlns:pdfuaid=\"{PDFUA_NS}\">\n\
{title_xml}{lang_xml}      <pdfuaid:part>{}</pdfuaid:part>\n\
    </rdf:Description>\n\
  </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>",
        escape_xml(part)
    )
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

    #[test]
    fn stamps_pdfua_metadata_and_survives_incremental_save() {
        let minimal_pdf = build_test_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>",
            ],
            None,
        );
        let mut container = PdfContainer::from_bytes(minimal_pdf).expect("open pdf");
        let stamped = stamp_metadata(
            &mut container,
            &PdfUaStampOptions {
                title: "DS-671.2 アクセシビリティ導入ガイドブック".to_string(),
                lang: "ja-JP".to_string(),
                pdfua_part: "1".to_string(),
                ensure_struct_tree: true,
            },
        )
        .expect("stamp pdfua");
        assert!(stamped.meets_baseline(), "issues: {:?}", stamped.issues());
        assert_eq!(stamped.declared_profile(), Some("PDF/UA-1"));

        crate::xmp::add_ai_disclosure(
            &mut container,
            "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia",
            Some("下書き <A & B>"),
            Some(r#"[{"name":"Example"}]"#),
            Some("fully-generated"),
            true,
        ).expect("add disclosure to existing XMP");
        let (_, catalog) = container.catalog().unwrap();
        let CosObj::Stream { dict, data } = container.deref(catalog.get(b"Metadata").unwrap()).unwrap() else {
            panic!("expected document XMP stream");
        };
        let bytes = container.decode_stream(&dict, &data).unwrap();
        let xml = roxmltree::Document::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
        let source = xml.descendants().find(|node| node.has_tag_name((
            "http://iptc.org/std/Iptc4xmpExt/2008-02-29/", "DigitalSourceType"
        ))).unwrap();
        assert!(source.attribute((RDF_NS, "resource")).unwrap().ends_with("/trainedAlgorithmicMedia"));
        assert!(xml.descendants().any(|node| node.has_tag_name((
            "https://docs.sorane.dev/ns/ai-disclosure/1.0/", "aiDisclosureNote"
        )) && node.text() == Some("下書き <A & B>")));
        assert!(xml.descendants().any(|node| node.has_tag_name((
            "http://www.aiim.org/pdfa/ns/extension/", "schemas"
        ))));

        let saved = container
            .save(crate::SaveMode::Incremental)
            .expect("incremental save");
        let mut reopened = PdfContainer::from_bytes(saved).expect("reopen stamped pdf");
        let after = inspect(&mut reopened).expect("inspect reopened pdfua");
        assert!(after.meets_baseline(), "issues after save: {:?}", after.issues());
        assert_eq!(after.lang.as_deref(), Some("ja-JP"));
        assert_eq!(after.declared_profile(), Some("PDF/UA-1"));
        assert!(after.has_title);
        assert!(after.marked);
        assert!(after.has_struct_tree);
        assert!(after.display_doc_title);
        assert!(!after.has_parent_tree);
        assert!(!after.meets_tagged_pdfua());
    }

    #[test]
    fn inspects_parent_tree_and_struct_roles_for_tagged_pdfua() {
        let tagged_pdf = build_test_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 4 0 R /ViewerPreferences << /DisplayDocTitle true >> >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>",
                "<< /Type /StructTreeRoot /ParentTree 5 0 R /K [6 0 R] >>",
                "<< /Nums [0 [7 0 R]] >>",
                "<< /Type /StructElem /S /Document /P 4 0 R /K [7 0 R 8 0 R 9 0 R 10 0 R] >>",
                "<< /Type /StructElem /S /H1 /P 6 0 R /T (見出し) >>",
                "<< /Type /StructElem /S /P /P 6 0 R >>",
                "<< /Type /StructElem /S /Table /P 6 0 R >>",
                "<< /Type /StructElem /S /Figure /P 6 0 R /Alt (構成図) >>",
            ],
            None,
        );
        let mut container = PdfContainer::from_bytes(tagged_pdf).expect("open tagged pdf");
        let stamped = stamp_metadata(
            &mut container,
            &PdfUaStampOptions {
                title: "Tagged PDF/UA-1 Sample".to_string(),
                lang: "ja-JP".to_string(),
                pdfua_part: "1".to_string(),
                ensure_struct_tree: false,
            },
        )
        .expect("stamp tagged pdf");
        assert!(stamped.meets_baseline(), "issues: {:?}", stamped.issues());
        assert!(stamped.has_parent_tree);
        assert!(stamped.marked);
        assert!(stamped.meets_tagged_pdfua());
        for expected in ["Document", "H1", "P", "Table", "Figure"] {
            assert!(
                stamped.struct_roles.iter().any(|r| r == expected),
                "missing role {expected} in {:?}",
                stamped.struct_roles
            );
        }
    }
}
