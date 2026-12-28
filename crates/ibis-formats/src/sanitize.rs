// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pre-publication / pre-submission risk inspection and sanitization for OOXML
//! documents (`.xlsx`, `.docx`, `.pptx`): metadata, hidden sheets/rows/cols,
//! comments, tracked changes, speaker notes, and PII pattern detection.

use ibis_ooxml::package::{Package, SaveOptions};
use ibis_ooxml::xml::{Document, NodeId};
use serde::{Deserialize, Serialize};

mod ooxml_hardening;
mod xlsx;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetadataRisk {
    pub creator: Option<String>,
    pub last_modified_by: Option<String>,
    pub company: Option<String>,
    pub manager: Option<String>,
    pub has_custom_props: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PiiFinding {
    /// `"email"`, `"phone_jp"`, or `"mynumber_candidate"`.
    pub kind: String,
    /// Part name (e.g. `xl/sharedStrings.xml`, `word/document.xml`).
    pub location: String,
    /// Masked preview so logs/reports do not leak raw PII.
    pub masked_preview: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RiskReport {
    pub format: String,
    pub metadata: MetadataRisk,
    pub hidden_sheets: Vec<String>,
    pub hidden_rows_count: usize,
    pub hidden_cols_count: usize,
    pub comments_count: usize,
    pub tracked_changes_count: usize,
    pub speaker_notes_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pivot_cache_parts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embedded_parts: Vec<String>,
    #[serde(default)]
    pub c2pa_images_count: usize,
    #[serde(default)]
    pub cropped_images_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_slides: Vec<usize>,
    #[serde(default)]
    pub off_slide_objects_count: usize,
    #[serde(default)]
    pub has_thumbnail: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub printer_settings_parts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_link_parts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_defined_names: Vec<String>,
    pub pii_findings: Vec<PiiFinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sensitivity_label: Option<crate::sensitivity::SensitivityLabel>,
}

/// Pre-publication / pre-distribution risk inspection summary for a PDF file.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PdfRiskReport {
    pub page_count: usize,
    pub is_encrypted: bool,
    pub info_fields: Vec<String>,
    pub has_xmp_metadata: bool,
    pub annotations_count: usize,
    pub embedded_files: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sensitivity_label: Option<crate::sensitivity::SensitivityLabel>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SanitizeOptions {
    pub strip_metadata: bool,
    pub remove_comments: bool,
    pub remove_hidden_sheets: bool,
    pub remove_hidden_rows_cols: bool,
    pub accept_tracked_changes: bool,
    pub remove_speaker_notes: bool,
    /// Losslessly strip C2PA/EXIF/XMP provenance segments from embedded JPEG/PNG images.
    /// Defaults to `false` so legitimate Content Credentials are preserved unless opted in.
    #[serde(default)]
    pub strip_image_provenance: bool,
    /// Preserve sensitivity / distribution / handling custom properties (`MSIP_Label_*`,
    /// `Sensitivity`, `Sorane_Distribution*`, etc.) when `strip_metadata` is enabled.
    /// Defaults to `true` so sanitization does not accidentally drop DLP classification labels.
    #[serde(default = "default_true")]
    pub preserve_sensitivity_metadata: bool,
    /// Irreversibly crop embedded images according to `<a:srcRect>` so pixels outside the visible crop frame cannot be recovered.
    #[serde(default)]
    pub crop_images_irreversibly: bool,
    /// Remove Excel pivot caches (`xl/pivotCache/*`) and pivot tables (`xl/pivotTables/*`).
    #[serde(default)]
    pub remove_pivot_caches: bool,
    /// Remove embedded OLE/package objects (`*/embeddings/*`).
    #[serde(default)]
    pub remove_embedded_objects: bool,
    /// Remove hidden PowerPoint slides (`show="0"`) and their exclusive notes slides.
    #[serde(default)]
    pub remove_hidden_slides: bool,
    /// Remove shapes positioned completely outside the PowerPoint slide canvas.
    #[serde(default)]
    pub remove_off_slide_objects: bool,
    /// Remove document thumbnails (`docProps/thumbnail.*`) and printer settings (`*/printerSettings/*`).
    #[serde(default = "default_true")]
    pub remove_thumbnails_and_printer_settings: bool,
    /// Remove Excel external workbook links, DB connections, query tables, hidden defined names, and external/UNC Word templates.
    #[serde(default)]
    pub remove_external_links_and_connections: bool,
}

impl Default for SanitizeOptions {
    fn default() -> Self {
        Self {
            strip_metadata: true,
            remove_comments: true,
            remove_hidden_sheets: true,
            remove_hidden_rows_cols: false,
            accept_tracked_changes: true,
            remove_speaker_notes: false,
            strip_image_provenance: false,
            preserve_sensitivity_metadata: true,
            crop_images_irreversibly: false,
            remove_pivot_caches: false,
            remove_embedded_objects: false,
            remove_hidden_slides: false,
            remove_off_slide_objects: false,
            remove_thumbnails_and_printer_settings: true,
            remove_external_links_and_connections: false,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SanitizeResult {
    pub cleared_metadata_fields: usize,
    pub removed_comment_parts: usize,
    pub removed_hidden_sheets: usize,
    pub removed_hidden_rows: usize,
    pub removed_hidden_cols: usize,
    pub accepted_tracked_changes: usize,
    pub removed_speaker_notes: usize,
    #[serde(default)]
    pub stripped_image_provenance_count: usize,
    #[serde(default)]
    pub preserved_sensitivity_properties_count: usize,
    #[serde(default)]
    pub cropped_images_count: usize,
    #[serde(default)]
    pub removed_pivot_caches: usize,
    #[serde(default)]
    pub removed_embedded_objects: usize,
    #[serde(default)]
    pub removed_hidden_slides: usize,
    #[serde(default)]
    pub removed_off_slide_objects: usize,
    #[serde(default)]
    pub removed_thumbnails_and_printer_settings: usize,
    #[serde(default)]
    pub removed_external_links: usize,
}

fn detect_format(pkg: &Package) -> &'static str {
    if pkg.contains("xl/workbook.xml") {
        "xlsx"
    } else if pkg.contains("word/document.xml") {
        "docx"
    } else if pkg.contains("ppt/presentation.xml") {
        "pptx"
    } else {
        "ooxml"
    }
}

fn first_child_text(doc: &Document, parent: NodeId, local_name: &str) -> Option<String> {
    let node = doc.children_named(parent, local_name).next()?;
    let txt = doc.text(node);
    let trimmed = txt.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn clear_child_text(doc: &mut Document, parent: NodeId, local_name: &str) -> bool {
    let nodes: Vec<NodeId> = doc.children_named(parent, local_name).collect();
    let mut changed = false;
    for n in nodes {
        if !doc.text(n).trim().is_empty() {
            doc.detach(n);
            changed = true;
        }
    }
    changed
}

/// Inspect an OOXML package (`.xlsx`, `.docx`, `.pptx`) for pre-publication risks.
pub fn inspect_ooxml_risks(bytes: &[u8]) -> Result<RiskReport, String> {
    let pkg = Package::open(bytes.to_vec()).map_err(|e| e.to_string())?;
    let format = detect_format(&pkg).to_string();
    let mut report = RiskReport {
        format,
        ..Default::default()
    };

    // 1. Metadata
    if pkg.contains("docProps/core.xml")
        && let Ok(doc) = pkg.xml("docProps/core.xml")
        && let Some(root) = doc.root_element()
    {
        report.metadata.creator = first_child_text(&doc, root, "creator");
        report.metadata.last_modified_by = first_child_text(&doc, root, "lastModifiedBy");
    }
    if pkg.contains("docProps/app.xml")
        && let Ok(doc) = pkg.xml("docProps/app.xml")
        && let Some(root) = doc.root_element()
    {
        report.metadata.company = first_child_text(&doc, root, "Company");
        report.metadata.manager = first_child_text(&doc, root, "Manager");
    }
    report.metadata.has_custom_props = pkg.contains("docProps/custom.xml");
    report.sensitivity_label = crate::sensitivity::inspect_ooxml_package_sensitivity(&pkg)
        .ok()
        .flatten();

    let part_names: Vec<String> = pkg.names().map(str::to_string).collect();

    // 2. Hidden sheets & rows/cols (XLSX)
    if pkg.contains("xl/workbook.xml")
        && let Ok(wb) = pkg.xml("xl/workbook.xml")
        && let Some(root) = wb.root_element()
        && let Some(sheets_el) = wb.children_named(root, "sheets").next()
    {
        for s in wb.children_named(sheets_el, "sheet") {
            let state = wb.attr(s, "state").unwrap_or("visible");
            if state == "hidden" || state == "veryHidden" {
                let name = wb.attr(s, "name").unwrap_or("(unnamed)").to_string();
                report.hidden_sheets.push(name);
            }
        }
    }

    for name in &part_names {
        if name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml")
            && let Ok(ws) = pkg.xml(name)
        {
            for id in ws.descendants(Document::ROOT) {
                match ws.local_name(id) {
                    "row" if ws.attr(id, "hidden") == Some("1") || ws.attr(id, "hidden") == Some("true") => {
                        report.hidden_rows_count += 1;
                    }
                    "col" if ws.attr(id, "hidden") == Some("1") || ws.attr(id, "hidden") == Some("true") => {
                        report.hidden_cols_count += 1;
                    }
                    _ => {}
                }
            }
        }

        // 3. Comments
        if is_comment_part(name) {
            if let Ok(cdoc) = pkg.xml(name) {
                let count = cdoc
                    .descendants(Document::ROOT)
                    .into_iter()
                    .filter(|&id| matches!(cdoc.local_name(id), "comment" | "threadedComment" | "cm"))
                    .count();
                report.comments_count += count.max(1);
            } else {
                report.comments_count += 1;
            }
        }

        // 4. Tracked changes (DOCX)
        if name.starts_with("word/") && name.ends_with(".xml") && !name.contains("_rels")
            && let Ok(wdoc) = pkg.xml(name)
        {
            report.tracked_changes_count += wdoc
                .descendants(Document::ROOT)
                .into_iter()
                .filter(|&id| matches!(wdoc.local_name(id), "ins" | "del" | "moveFrom" | "moveTo"))
                .count();
        }

        // 5. Speaker notes (PPTX)
        if name.starts_with("ppt/notesSlides/notesSlide") && name.ends_with(".xml")
            && let Ok(ndoc) = pkg.xml(name)
        {
            let txt = collect_all_text(&ndoc);
            if !txt.trim().is_empty() {
                report.speaker_notes_count += 1;
            }
        }

        // 5b. Pivot caches (XLSX) and embedded files/OLE objects (XLSX/DOCX/PPTX)
        if name.starts_with("xl/pivotCache/") && name.ends_with(".xml") {
            report.pivot_cache_parts.push(name.clone());
        }
        if name.starts_with("xl/embeddings/")
            || name.starts_with("word/embeddings/")
            || name.starts_with("ppt/embeddings/")
        {
            report.embedded_parts.push(name.clone());
        }
        if (name.starts_with("word/media/")
            || name.starts_with("ppt/media/")
            || name.starts_with("xl/media/"))
            && let Ok(raw) = pkg.read(name)
            && let Some(mime) = crate::c2pa_inspect::detect_image_mime(&raw, Some(name))
            && mime != "application/pdf"
            && crate::c2pa_inspect::inspect_image_bytes(name, mime, &raw)
                .status
                .has_manifest()
        {
            report.c2pa_images_count += 1;
        }

        // 6. PII scan on text-bearing XML parts
        if is_text_scan_part(name)
            && let Ok(doc) = pkg.xml(name)
        {
            let text = collect_all_text(&doc);
            scan_pii_in_text(&text, name, &mut report.pii_findings);
        }
    }

    ooxml_hardening::inspect_ooxml_hardening(&pkg, &part_names, &mut report);

    Ok(report)
}

/// Inspect a PDF file for pre-distribution risks (metadata, XMP stream, annotations,
/// embedded attachments, encryption status, and sensitivity label).
pub fn inspect_pdf_risks(bytes: &[u8]) -> Result<PdfRiskReport, String> {
    use ibis_pdf::{CosObj, PdfContainer, scene::collect_pages};

    let mut container = match PdfContainer::from_bytes(bytes.to_vec()) {
        Ok(c) => c,
        Err(e) if e.kind() == ibis_pdf::ErrorKind::NeedsPassword => {
            return Ok(PdfRiskReport {
                is_encrypted: true,
                ..Default::default()
            });
        }
        Err(e) => return Err(e.to_string()),
    };

    let pages = collect_pages(&mut container).map_err(|e| e.to_string())?;
    let mut report = PdfRiskReport {
        page_count: pages.len(),
        is_encrypted: container.is_encrypted(),
        sensitivity_label: crate::sensitivity::inspect_pdf_sensitivity(bytes)
            .ok()
            .flatten(),
        ..Default::default()
    };

    let trailer = container.revisions()[container.latest_revision_index()]
        .trailer
        .clone();

    if let Some(info_ref) = trailer.get(b"Info").cloned()
        && let Ok(info_obj) = container.deref(&info_ref)
        && let Some(info_dict) = info_obj.as_dict()
    {
        for (k, _) in info_dict.entries() {
            report.info_fields.push(String::from_utf8_lossy(k).into_owned());
        }
    }

    if let Some(root_ref) = trailer.get(b"Root").cloned()
        && let Ok(root_obj) = container.deref(&root_ref)
        && let Some(root_dict) = root_obj.as_dict()
    {
        report.has_xmp_metadata = root_dict.get(b"Metadata").is_some();
        if let Some(names_ref) = root_dict.get(b"Names").cloned()
            && let Ok(names_obj) = container.deref(&names_ref)
            && let Some(names_dict) = names_obj.as_dict()
            && let Some(ef_ref) = names_dict.get(b"EmbeddedFiles").cloned()
            && let Ok(ef_obj) = container.deref(&ef_ref)
            && let Some(ef_dict) = ef_obj.as_dict()
            && let Some(arr) = ef_dict.get_array(b"Names")
        {
            for pair in arr.chunks(2) {
                if let Some(CosObj::Str(name)) = pair.first() {
                    report.embedded_files.push(name.to_text_lossy());
                }
            }
        }
    }

    for page in &pages {
        if let Ok(page_obj) = container.resolve(page.object_id)
            && let Some(pdict) = page_obj.as_dict()
            && let Some(annots_ref) = pdict.get(b"Annots").cloned()
            && let Ok(CosObj::Array(annots)) = container.deref(&annots_ref)
        {
            report.annotations_count += annots.len();
        }
    }

    Ok(report)
}

/// Sanitize an OOXML package (`.xlsx`, `.docx`, `.pptx`) according to `opts`.
pub fn sanitize_ooxml(bytes: &[u8], opts: SanitizeOptions) -> Result<(Vec<u8>, SanitizeResult), String> {
    let mut pkg = Package::open(bytes.to_vec()).map_err(|e| e.to_string())?;
    let mut res = SanitizeResult::default();

    // 1. Metadata
    if opts.strip_metadata {
        if pkg.contains("docProps/core.xml") {
            let doc = pkg.xml_mut("docProps/core.xml").map_err(|e| e.to_string())?;
            if let Some(root) = doc.root_element() {
                for field in ["creator", "lastModifiedBy", "keywords", "description", "subject"] {
                    if clear_child_text(doc, root, field) {
                        res.cleared_metadata_fields += 1;
                    }
                }
            }
        }
        if pkg.contains("docProps/app.xml") {
            let doc = pkg.xml_mut("docProps/app.xml").map_err(|e| e.to_string())?;
            if let Some(root) = doc.root_element() {
                for field in ["Company", "Manager", "Template"] {
                    if clear_child_text(doc, root, field) {
                        res.cleared_metadata_fields += 1;
                    }
                }
            }
        }
        if pkg.contains("docProps/custom.xml") {
            let mut drop_whole_part = true;
            if opts.preserve_sensitivity_metadata
                && let Ok(doc) = pkg.xml_mut("docProps/custom.xml")
                && let Some(root) = doc.root_element()
            {
                let mut kept = 0usize;
                let mut to_remove = Vec::new();
                for prop in doc.children_named(root, "property") {
                    let is_sens = doc
                        .attr(prop, "name")
                        .is_some_and(crate::sensitivity::is_sensitivity_property_name);
                    if is_sens {
                        kept += 1;
                    } else {
                        to_remove.push(prop);
                    }
                }
                if kept > 0 {
                    drop_whole_part = false;
                    let removed = to_remove.len();
                    for node in to_remove {
                        doc.detach(node);
                    }
                    // Renumber pid attributes sequentially starting from 2 per ECMA-376.
                    let remaining: Vec<NodeId> = doc.children_named(root, "property").collect();
                    for (idx, prop) in remaining.into_iter().enumerate() {
                        doc.set_attr(prop, "pid", &(idx + 2).to_string());
                    }
                    res.preserved_sensitivity_properties_count = kept;
                    if removed > 0 {
                        res.cleared_metadata_fields += removed;
                    }
                }
            }
            if drop_whole_part {
                pkg.remove("docProps/custom.xml");
                let _ = pkg.remove_override("docProps/custom.xml");
                res.cleared_metadata_fields += 1;
            }
        }
    }

    let part_names: Vec<String> = pkg.names().map(str::to_string).collect();

    // 2. Comments
    if opts.remove_comments {
        for name in &part_names {
            if is_comment_part(name) || name == "ppt/authors.xml" {
                pkg.remove(name);
                let _ = pkg.remove_override(name);
                res.removed_comment_parts += 1;
            }
        }
        // Clean dangling comment relationships in all .rels parts
        let rels_parts: Vec<String> = pkg
            .names()
            .filter(|n| n.ends_with(".rels"))
            .map(str::to_string)
            .collect();
        for rpart in rels_parts {
            if let Ok(doc) = pkg.xml_mut(&rpart)
                && let Some(root) = doc.root_element()
            {
                let to_remove: Vec<NodeId> = doc
                    .children_named(root, "Relationship")
                    .filter(|&r| {
                        doc.attr(r, "Type").is_some_and(|t| {
                            t.ends_with("/comments")
                                || t.ends_with("/threadedComment")
                                || t.ends_with("/commentAuthors")
                                || t.ends_with("/vmlDrawing")
                        })
                    })
                    .collect();
                for r in to_remove {
                    doc.detach(r);
                }
            }
        }
    }

    // 3–4. Hidden sheets, rows and columns (XLSX)
    if (opts.remove_hidden_sheets || opts.remove_hidden_rows_cols) && pkg.contains("xl/workbook.xml") {
        xlsx::remove_hidden_data(&mut pkg, &opts, &mut res)?;
    }

    // 5. Accept tracked changes (DOCX): unwrap <w:ins>, delete <w:del>
    if opts.accept_tracked_changes {
        for name in &part_names {
            if name.starts_with("word/") && name.ends_with(".xml") && !name.contains("_rels") && pkg.contains(name)
                && let Ok(wdoc) = pkg.xml_mut(name)
            {
                let dels: Vec<NodeId> = wdoc
                    .descendants(Document::ROOT)
                    .into_iter()
                    .filter(|&id| matches!(wdoc.local_name(id), "del" | "moveFrom"))
                    .collect();
                for d in dels {
                    wdoc.detach(d);
                    res.accepted_tracked_changes += 1;
                }
                // For <w:ins> and <w:moveTo>, move children before node then detach wrapper
                loop {
                    let next_ins = wdoc
                        .descendants(Document::ROOT)
                        .into_iter()
                        .find(|&id| matches!(wdoc.local_name(id), "ins" | "moveTo"));
                    let Some(ins_id) = next_ins else {
                        break;
                    };
                    let children: Vec<NodeId> = wdoc.children(ins_id).to_vec();
                    for ch in children {
                        wdoc.insert_before(ins_id, ch);
                    }
                    wdoc.detach(ins_id);
                    res.accepted_tracked_changes += 1;
                }
            }
        }
    }

    // 6. Remove speaker notes (PPTX)
    if opts.remove_speaker_notes {
        for name in &part_names {
            if name.starts_with("ppt/notesSlides/notesSlide") && name.ends_with(".xml") && pkg.contains(name) {
                pkg.remove(name);
                let _ = pkg.remove_override(name);
                res.removed_speaker_notes += 1;
            }
        }
    }

    // 7. Optional lossless image provenance stripping (C2PA / EXIF / XMP in JPEG/PNG media)
    if opts.strip_image_provenance {
        for name in &part_names {
            if (name.starts_with("word/media/")
                || name.starts_with("ppt/media/")
                || name.starts_with("xl/media/"))
                && pkg.contains(name)
                && let Ok(raw) = pkg.read(name)
                && let Some(stripped) = crate::c2pa_inspect::strip_image_provenance(&raw)
            {
                pkg.set_bytes(name, stripped);
                res.stripped_image_provenance_count += 1;
            }
        }
    }

    // 8. Blind-spot hardening (cropped pixels, pivot caches, embedded objects, hidden slides, off-slide objects, thumbnails/printerSettings, external links)
    ooxml_hardening::sanitize_ooxml_hardening(&mut pkg, &opts, &mut res)?;

    let out = pkg.save(SaveOptions::default()).map_err(|e| e.to_string())?;
    Ok((out, res))
}

fn is_comment_part(name: &str) -> bool {
    (name.starts_with("xl/comments") && name.ends_with(".xml"))
        || (name.starts_with("xl/threadedComments/") && name.ends_with(".xml"))
        || (name.starts_with("word/comments") && name.ends_with(".xml"))
        || (name.starts_with("ppt/comments/") && name.ends_with(".xml"))
}

fn is_text_scan_part(name: &str) -> bool {
    name == "xl/sharedStrings.xml"
        || (name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml"))
        || name == "word/document.xml"
        || (name.starts_with("ppt/slides/slide") && name.ends_with(".xml"))
}

fn collect_all_text(doc: &Document) -> String {
    doc.root_element()
        .map(|r| doc.text(r))
        .unwrap_or_default()
}

/// Official Japanese My Number (12-digit Individual Number) check-digit validator,
/// backed by `sorane_xml::is_valid_my_number` with repeated-digit rejection.
pub fn is_valid_mynumber_12(digits: &str) -> bool {
    let bytes = digits.as_bytes();
    if bytes.len() != 12 || !bytes.iter().all(u8::is_ascii_digit) {
        return false;
    }
    // Reject trivial repeated digits like 000000000000
    if bytes.iter().all(|&b| b == bytes[0]) {
        return false;
    }
    sorane_xml::is_valid_my_number(digits)
}

fn build_cdr_options(strict: bool) -> sorane_xml::DisarmOptions {
    let mut opts = sorane_xml::DisarmOptions::default();
    opts.profile = if strict {
        sorane_xml::DisarmProfile::Strict
    } else {
        sorane_xml::DisarmProfile::GovDocument
    };
    opts
}

/// Disarm and reconstruct untrusted XML bytes using `sorane-xml` 1.1 pure-Rust CDR.
pub fn disarm_xml_bytes(bytes: &[u8], strict: bool) -> Result<sorane_xml::DisarmedXml, String> {
    sorane_xml::disarm_xml(bytes, &build_cdr_options(strict)).map_err(|e| e.to_string())
}

/// Disarm and reconstruct untrusted SVG bytes using `sorane-xml` 1.1 strict allowlist CDR.
pub fn disarm_svg_bytes(bytes: &[u8], strict: bool) -> Result<sorane_xml::DisarmedXml, String> {
    sorane_xml::disarm_svg(bytes, &build_cdr_options(strict)).map_err(|e| e.to_string())
}

/// Disarm and repack an untrusted ZIP archive using `sorane-xml` 1.1 pure-Rust CDR.
pub fn disarm_zip_bytes(bytes: &[u8], strict: bool) -> Result<sorane_xml::DisarmedZip, String> {
    sorane_xml::disarm_zip(bytes, &build_cdr_options(strict)).map_err(|e| e.to_string())
}

fn scan_pii_in_text(text: &str, location: &str, out: &mut Vec<PiiFinding>) {
    // Cap per part to avoid huge reports
    let mut count = 0usize;
    for token in text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '、' | '。' | '(' | ')' | '（' | '）' | '<' | '>')) {
        if count >= 20 {
            break;
        }
        let t = token.trim_matches(|c: char| matches!(c, '"' | '\'' | '.' | ':'));
        if t.is_empty() {
            continue;
        }
        // Email
        if let Some((local, domain)) = t.split_once('@')
            && !local.is_empty()
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && t.bytes().all(|b| b.is_ascii_graphic())
        {
            let prefix: String = local.chars().take(2).collect();
            out.push(PiiFinding {
                kind: "email".to_string(),
                location: location.to_string(),
                masked_preview: format!("{prefix}***@{domain}"),
            });
            count += 1;
            continue;
        }
        // Digits-only extraction for phone / My Number
        let digits: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() == 12 && is_valid_mynumber_12(&digits) {
            out.push(PiiFinding {
                kind: "mynumber_candidate".to_string(),
                location: location.to_string(),
                masked_preview: format!("{}-****-{}", &digits[..4], &digits[8..]),
            });
            count += 1;
            continue;
        }
        if t.starts_with('0')
            && t.contains('-')
            && (10..=11).contains(&digits.len())
            && t.chars().all(|c| c.is_ascii_digit() || c == '-')
        {
            out.push(PiiFinding {
                kind: "phone_jp".to_string(),
                location: location.to_string(),
                masked_preview: format!("{}-****-{}", &digits[..3], &digits[digits.len() - 4..]),
            });
            count += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    fn make_test_xlsx() -> Vec<u8> {
        let mut w = Writer::new();
        w.add(
            "[Content_Types].xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/comments1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"/>
  <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
</Types>"#,
        ).unwrap();
        w.add(
            "_rels/.rels",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
</Relationships>"#,
        ).unwrap();
        w.add(
            "docProps/core.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:creator>Taro Yamada</dc:creator>
  <cp:lastModifiedBy>Hanako Sato</cp:lastModifiedBy>
</cp:coreProperties>"#,
        ).unwrap();
        w.add(
            "xl/workbook.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Public" sheetId="1" r:id="rId1"/>
    <sheet name="HiddenRoster" sheetId="2" state="hidden" r:id="rId2"/>
  </sheets>
</workbook>"#,
        ).unwrap();
        w.add(
            "xl/_rels/workbook.xml.rels",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
</Relationships>"#,
        ).unwrap();
        w.add(
            "xl/worksheets/sheet1.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>Contact: clerk@city.example.jp 03-1234-5678</t></is></c></row>
    <row r="2" hidden="1"><c r="A2" t="inlineStr"><is><t>SecretRow</t></is></c></row>
  </sheetData>
</worksheet>"#,
        ).unwrap();
        w.add(
            "xl/worksheets/sheet2.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#,
        ).unwrap();
        w.add(
            "xl/comments1.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><commentList><comment ref="A1"><text><t>Internal note</t></text></comment></commentList></comments>"#,
        ).unwrap();
        w.finish().unwrap()
    }

    #[test]
    fn mynumber_check_digit_validation() {
        // Compute a valid 12-digit My Number from 11 digits: 12345678901
        // n=1..11 from right: p = [1,0,9,8,7,6,5,4,3,2,1], q = [2,3,4,5,6,7,2,3,4,5,6]
        // sum = 1*2 + 0*3 + 9*4 + 8*5 + 7*6 + 6*7 + 5*2 + 4*3 + 3*4 + 2*5 + 1*6
        //     = 2 + 0 + 36 + 40 + 42 + 42 + 10 + 12 + 12 + 10 + 6 = 212
        // 212 % 11 = 3 -> check = 11 - 3 = 8
        assert!(is_valid_mynumber_12("123456789018"));
        assert!(!is_valid_mynumber_12("123456789019"));
        assert!(!is_valid_mynumber_12("000000000000"));
    }

    #[test]
    fn inspect_and_sanitize_xlsx() {
        let raw = make_test_xlsx();
        let report = inspect_ooxml_risks(&raw).unwrap();
        assert_eq!(report.format, "xlsx");
        assert_eq!(report.metadata.creator.as_deref(), Some("Taro Yamada"));
        assert_eq!(report.hidden_sheets, vec!["HiddenRoster"]);
        assert_eq!(report.hidden_rows_count, 1);
        assert_eq!(report.comments_count, 1);
        assert!(report.pii_findings.iter().any(|p| p.kind == "email"));
        assert!(report.pii_findings.iter().any(|p| p.kind == "phone_jp"));

        let (sanitized, res) = sanitize_ooxml(
            &raw,
            SanitizeOptions {
                strip_metadata: true,
                remove_comments: true,
                remove_hidden_sheets: true,
                remove_hidden_rows_cols: true,
                accept_tracked_changes: true,
                remove_speaker_notes: false,
                strip_image_provenance: false,
                preserve_sensitivity_metadata: true,
                ..SanitizeOptions::default()
            },
        )
        .unwrap();
        assert_eq!(res.cleared_metadata_fields, 2);
        assert_eq!(res.removed_comment_parts, 1);
        assert_eq!(res.removed_hidden_sheets, 1);
        assert_eq!(res.removed_hidden_rows, 1);

        let after = inspect_ooxml_risks(&sanitized).unwrap();
        assert!(after.metadata.creator.is_none());
        assert!(after.hidden_sheets.is_empty());
        assert_eq!(after.hidden_rows_count, 0);
        assert_eq!(after.comments_count, 0);
    }

    #[test]
    fn sanitize_preserves_sensitivity_but_strips_other_custom_properties() {
        let mut pkg = Package::open(make_test_xlsx()).unwrap();
        let custom = r#"<?xml version="1.0" encoding="UTF-8"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"
            xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="InternalProjectSecret"><vt:lpwstr>ProjectOrion</vt:lpwstr></property>
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="3" name="Sensitivity"><vt:lpwstr>社外秘</vt:lpwstr></property>
  <property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="4" name="Sorane_DistributionScope"><vt:lpwstr>経営会議限定</vt:lpwstr></property>
</Properties>"#;
        pkg.set_bytes("docProps/custom.xml", custom.as_bytes().to_vec());
        let with_custom = pkg.save(SaveOptions::default()).unwrap();

        let (preserved_bytes, res) = sanitize_ooxml(&with_custom, SanitizeOptions::default()).unwrap();
        assert_eq!(res.preserved_sensitivity_properties_count, 2);
        let label = crate::sensitivity::inspect_ooxml_sensitivity(&preserved_bytes)
            .unwrap()
            .expect("sensitivity label must survive default sanitization");
        assert_eq!(label.display_name, "社外秘");
        assert_eq!(label.distribution_scope.as_deref(), Some("経営会議限定"));
        let preserved_pkg = Package::open(preserved_bytes).unwrap();
        let custom_text = String::from_utf8(preserved_pkg.read("docProps/custom.xml").unwrap()).unwrap();
        assert!(!custom_text.contains("InternalProjectSecret"));

        let (stripped_bytes, res_strip) = sanitize_ooxml(
            &with_custom,
            SanitizeOptions {
                preserve_sensitivity_metadata: false,
                ..SanitizeOptions::default()
            },
        )
        .unwrap();
        assert_eq!(res_strip.preserved_sensitivity_properties_count, 0);
        assert!(crate::sensitivity::inspect_ooxml_sensitivity(&stripped_bytes).unwrap().is_none());
    }

    fn make_two_half_png(width: u32, height: u32) -> Vec<u8> {
        let mut img = image::RgbaImage::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let px = if x < width / 2 {
                    image::Rgba([220, 20, 20, 255]) // left half: secret red
                } else {
                    image::Rgba([20, 180, 40, 255]) // right half: public green
                };
                img.put_pixel(x, y, px);
            }
        }
        let mut buf = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    #[test]
    fn sanitize_irreversibly_crops_exclusive_and_shared_src_rect_images() {
        let png = make_two_half_png(100, 40);
        let mut w = Writer::new();
        w.add(
            "[Content_Types].xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
  <Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>
</Types>"#,
        ).unwrap();
        w.add(
            "_rels/.rels",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
</Relationships>"#,
        ).unwrap();
        w.add(
            "ppt/presentation.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst>
  <p:sldSz cx="9144000" cy="6858000"/>
</p:presentation>"#,
        ).unwrap();
        w.add(
            "ppt/_rels/presentation.xml.rels",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
</Relationships>"#,
        ).unwrap();
        // image1.png cropped to right half (l="50000"), image2.png used BOTH cropped and uncropped!
        w.add(
            "ppt/slides/slide1.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
       xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:cSld><p:spTree>
    <p:pic><p:blipFill><a:blip r:embed="rId1"/><a:srcRect l="50000"/></p:blipFill></p:pic>
    <p:pic><p:blipFill><a:blip r:embed="rId2"/><a:srcRect l="50000"/></p:blipFill></p:pic>
    <p:pic><p:blipFill><a:blip r:embed="rId2"/></p:blipFill></p:pic>
  </p:spTree></p:cSld>
</p:sld>"#,
        ).unwrap();
        w.add(
            "ppt/slides/_rels/slide1.xml.rels",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image2.png"/>
</Relationships>"#,
        ).unwrap();
        w.add("ppt/media/image1.png", EntryMeta::new(), &png).unwrap();
        w.add("ppt/media/image2.png", EntryMeta::new(), &png).unwrap();
        let pkg_bytes = w.finish().unwrap();

        let report = inspect_ooxml_risks(&pkg_bytes).unwrap();
        assert_eq!(report.cropped_images_count, 2);

        let (out, res) = sanitize_ooxml(
            &pkg_bytes,
            SanitizeOptions {
                crop_images_irreversibly: true,
                ..SanitizeOptions::default()
            },
        )
        .unwrap();
        assert_eq!(res.cropped_images_count, 2);

        let after = inspect_ooxml_risks(&out).unwrap();
        assert_eq!(after.cropped_images_count, 0);

        let out_pkg = Package::open(out).unwrap();
        // Exclusive image1.png was overwritten in-place at 50x40 with ZERO secret red pixels!
        let img1 = image::load_from_memory(&out_pkg.read("ppt/media/image1.png").unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(img1.dimensions(), (50, 40));
        assert_eq!(img1.get_pixel(0, 0).0[1], 180);
        // Shared image2.png stayed 100x40 for the uncropped pic, while a cropped_1.png was created at 50x40.
        let img2 = image::load_from_memory(&out_pkg.read("ppt/media/image2.png").unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(img2.dimensions(), (100, 40));
        let cropped = image::load_from_memory(&out_pkg.read("ppt/media/cropped_1.png").unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(cropped.dimensions(), (50, 40));
        assert_eq!(cropped.get_pixel(0, 0).0[1], 180);
    }

    #[test]
    fn sanitize_removes_pptx_hidden_slides_off_slide_objects_thumbnails_and_links() {
        let mut w = Writer::new();
        w.add(
            "[Content_Types].xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="jpeg" ContentType="image/jpeg"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
  <Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>
  <Override PartName="/ppt/slides/slide2.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>
  <Override PartName="/ppt/notesSlides/notesSlide2.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"/>
</Types>"#,
        ).unwrap();
        w.add(
            "_rels/.rels",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail" Target="docProps/thumbnail.jpeg"/>
</Relationships>"#,
        ).unwrap();
        w.add("docProps/thumbnail.jpeg", EntryMeta::new(), b"fake-thumb").unwrap();
        w.add(
            "ppt/presentation.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rId1"/>
    <p:sldId id="257" r:id="rId2"/>
  </p:sldIdLst>
  <p:sldSz cx="9144000" cy="6858000"/>
</p:presentation>"#,
        ).unwrap();
        w.add(
            "ppt/_rels/presentation.xml.rels",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>
</Relationships>"#,
        ).unwrap();
        w.add(
            "ppt/slides/slide1.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:cSld><p:spTree>
    <p:sp><p:spPr><a:xfrm><a:off x="100000" y="100000"/><a:ext cx="1000000" cy="500000"/></a:xfrm></p:spPr><p:txBody><a:p><a:r><a:t>Visible Title</a:t></a:r></a:p></p:txBody></p:sp>
    <p:sp><p:spPr><a:xfrm><a:off x="-5000000" y="100000"/><a:ext cx="1000000" cy="500000"/></a:xfrm></p:spPr><p:txBody><a:p><a:r><a:t>OffSlideSecretNote</a:t></a:r></a:p></p:txBody></p:sp>
  </p:spTree></p:cSld>
</p:sld>"#,
        ).unwrap();
        w.add(
            "ppt/slides/_rels/slide1.xml.rels",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject" Target="../embeddings/secret.bin"/>
  <Relationship Id="rId10" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="file://fileserver/internal/secret.xlsx" TargetMode="External"/>
</Relationships>"#,
        ).unwrap();
        w.add("ppt/embeddings/secret.bin", EntryMeta::new(), b"ole-bytes").unwrap();
        w.add(
            "ppt/slides/slide2.xml",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld show="0" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree/></p:cSld></p:sld>"#,
        ).unwrap();
        w.add(
            "ppt/slides/_rels/slide2.xml.rels",
            EntryMeta::new(),
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide2.xml"/>
</Relationships>"#,
        ).unwrap();
        w.add(
            "ppt/notesSlides/notesSlide2.xml",
            EntryMeta::new(),
            br#"<p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld/></p:notes>"#,
        ).unwrap();
        let pkg_bytes = w.finish().unwrap();

        let report = inspect_ooxml_risks(&pkg_bytes).unwrap();
        assert!(report.has_thumbnail);
        assert_eq!(report.hidden_slides, vec![2]);
        assert_eq!(report.off_slide_objects_count, 1);
        assert_eq!(report.embedded_parts, vec!["ppt/embeddings/secret.bin"]);
        assert!(!report.external_link_parts.is_empty());

        let (out, res) = sanitize_ooxml(
            &pkg_bytes,
            SanitizeOptions {
                remove_hidden_slides: true,
                remove_off_slide_objects: true,
                remove_embedded_objects: true,
                remove_external_links_and_connections: true,
                remove_thumbnails_and_printer_settings: true,
                ..SanitizeOptions::default()
            },
        )
        .unwrap();
        assert_eq!(res.removed_hidden_slides, 1);
        assert_eq!(res.removed_off_slide_objects, 1);
        assert_eq!(res.removed_embedded_objects, 1);
        assert_eq!(res.removed_thumbnails_and_printer_settings, 1);
        assert_eq!(res.removed_external_links, 1);

        let after = inspect_ooxml_risks(&out).unwrap();
        assert!(!after.has_thumbnail);
        assert!(after.hidden_slides.is_empty());
        assert_eq!(after.off_slide_objects_count, 0);
        assert!(after.embedded_parts.is_empty());
        assert!(after.external_link_parts.is_empty());

        let out_pkg = Package::open(out).unwrap();
        assert!(!out_pkg.contains("ppt/slides/slide2.xml"));
        assert!(!out_pkg.contains("ppt/notesSlides/notesSlide2.xml"));
        assert!(!out_pkg.contains("ppt/embeddings/secret.bin"));
        assert!(!out_pkg.contains("docProps/thumbnail.jpeg"));
        let slide1_text = String::from_utf8(out_pkg.read("ppt/slides/slide1.xml").unwrap()).unwrap();
        assert!(slide1_text.contains("Visible Title"));
        assert!(!slide1_text.contains("OffSlideSecretNote"));
    }

    #[test]
    fn sanitize_removes_xlsx_pivot_caches_printer_settings_and_hidden_defined_names() {
        let mut pkg = Package::open(make_test_xlsx()).unwrap();
        pkg.set_bytes(
            "xl/workbook.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Public" sheetId="1" r:id="rId1"/></sheets>
  <definedNames><definedName name="_SecretInternalRange" hidden="1">Hidden!A1:Z9</definedName></definedNames>
  <pivotCaches><pivotCache cacheId="1" r:id="rId3"/></pivotCaches>
</workbook>"#.to_vec(),
        );
        pkg.set_bytes(
            "xl/_rels/workbook.xml.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotCacheDefinition" Target="pivotCache/pivotCacheDefinition1.xml"/>
  <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLink" Target="externalLinks/externalLink1.xml"/>
</Relationships>"#.to_vec(),
        );
        pkg.set_bytes("xl/pivotCache/pivotCacheDefinition1.xml", b"<pivotCacheDefinition/>".to_vec());
        pkg.set_bytes("xl/pivotCache/pivotCacheRecords1.xml", b"<pivotCacheRecords><r><s v=\"SecretPivotRow\"/></r></pivotCacheRecords>".to_vec());
        pkg.set_bytes("xl/externalLinks/externalLink1.xml", b"<externalLink/>".to_vec());
        pkg.set_bytes("xl/connections.xml", b"<connections/>".to_vec());
        pkg.set_bytes("xl/printerSettings/printerSettings1.bin", b"\\\\corp-print\\hp-floor3".to_vec());
        pkg.remove("xl/worksheets/sheet2.xml");
        let bytes = pkg.save(SaveOptions::default()).unwrap();

        let report = inspect_ooxml_risks(&bytes).unwrap();
        assert_eq!(report.pivot_cache_parts.len(), 2);
        assert_eq!(report.printer_settings_parts, vec!["xl/printerSettings/printerSettings1.bin"]);
        assert_eq!(report.hidden_defined_names, vec!["_SecretInternalRange"]);
        assert!(report.external_link_parts.iter().any(|p| p == "xl/connections.xml"));

        let (out, res) = sanitize_ooxml(
            &bytes,
            SanitizeOptions {
                remove_pivot_caches: true,
                remove_external_links_and_connections: true,
                remove_thumbnails_and_printer_settings: true,
                ..SanitizeOptions::default()
            },
        )
        .unwrap();
        assert_eq!(res.removed_pivot_caches, 2);
        assert!(res.removed_external_links >= 3);
        assert_eq!(res.removed_thumbnails_and_printer_settings, 1);

        let after = inspect_ooxml_risks(&out).unwrap();
        assert!(after.pivot_cache_parts.is_empty());
        assert!(after.printer_settings_parts.is_empty());
        assert!(after.hidden_defined_names.is_empty());
        assert!(after.external_link_parts.is_empty());
    }

    #[test]
    fn disarms_svg_xml_and_zip_via_sorane_xml_cdr() {
        let svg = br#"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
  <script>alert(1)</script>
  <rect x="0" y="0" width="50" height="50" onclick="evil()"/>
</svg>"#;
        let disarmed_svg = disarm_svg_bytes(svg, true).expect("disarm svg");
        assert!(disarmed_svg.is_svg);
        assert!(disarmed_svg.report.output_safe);
        assert!(!disarmed_svg.xml.contains("<script"));
        assert!(!disarmed_svg.xml.contains("onclick"));
        assert!(disarmed_svg.xml.contains("<rect"));

        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<!-- comment -->
<?custom-pi data?>
<Notice><Body>Safe</Body></Notice>"#;
        let disarmed_xml = disarm_xml_bytes(xml, true).expect("disarm xml");
        assert!(disarmed_xml.report.output_safe);
        assert_eq!(disarmed_xml.report.input_sha256.len(), 64);
        assert_eq!(disarmed_xml.report.output_sha256.len(), 64);
        assert!(!disarmed_xml.xml.contains("custom-pi"));
        assert!(disarmed_xml.report.to_sarif_json().contains("2.1.0"));

        let mut writer = ibis_ooxml::zip::Writer::new();
        writer
            .add("notice.xml", ibis_ooxml::zip::EntryMeta::new(), xml)
            .unwrap();
        let zip = writer.finish().unwrap();
        let disarmed_zip = disarm_zip_bytes(&zip, true).expect("disarm zip");
        assert!(disarmed_zip.report.output_safe);
        assert!(disarmed_zip.retained_entries.iter().any(|e| e == "notice.xml"));
    }
}
