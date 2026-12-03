// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Local, bounded content checks for delivery. A format match is not an antivirus verdict.

use crate::binary_inspect::{DetectedFormat as F, sniff_format};
use ibis_ooxml::zip::Archive;
use ibis_pdf::{CosDict, CosObj, ObjectId, PdfContainer};
use serde::Serialize;
use std::{collections::HashSet, sync::Arc};

const MAX_BYTES: usize = 25 * 1024 * 1024;
const MAX_ZIP_TOTAL: usize = 128 * 1024 * 1024;
const MAX_XML: usize = 4 * 1024 * 1024;

#[derive(Default, Debug, PartialEq, Eq, Serialize)]
pub struct RecipientHints {
    pub did: Vec<String>,
    pub corporate_number: Vec<String>,
    pub alias: Vec<String>,
    pub name: Vec<String>,
}

impl RecipientHints {
    fn record(&mut self, label: &str, value: &str) {
        let values = match label.trim() {
            "recipient_did" | "宛先DID" => &mut self.did,
            "recipient_corporate_number" | "宛先法人番号" | "送付先法人番号" => {
                &mut self.corporate_number
            }
            "recipient_alias" | "宛先エイリアス" => &mut self.alias,
            "recipient_name" | "宛先" | "送付先" | "提出先" => &mut self.name,
            _ => return,
        };
        let value = value.trim().trim_matches(['"', '\'']).trim();
        if !value.is_empty()
            && value.len() <= 4096
            && values.len() < 16
            && !value.chars().any(char::is_control)
            && !values.iter().any(|v| v == value)
        {
            values.push(value.to_owned());
        }
    }

    fn lines<'a>(&mut self, lines: impl IntoIterator<Item = &'a str>) {
        for line in lines {
            if let Some((label, value)) = line.trim().split_once([':', '：']) {
                self.record(label, value);
            }
        }
    }

    fn json(&mut self, value: &serde_json::Value) {
        for (key, nested) in [
            ("recipient_did", "did"),
            ("recipient_corporate_number", "corporate_number"),
            ("recipient_alias", "alias"),
            ("recipient_name", "name"),
        ] {
            for field in [
                value.get(key),
                value.get("recipient").and_then(|r| r.get(nested)),
            ] {
                if let Some(value) = field.and_then(serde_json::Value::as_str) {
                    self.record(key, value);
                }
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DeliveryDocumentCheck {
    pub detected: Option<F>,
    pub mime_type: Option<&'static str>,
    /// Stable rejection reason; absent after a supported structural check.
    pub rejection: Option<&'static str>,
    pub recipients: RecipientHints,
}

fn text_format(bytes: &[u8], filename: &str, detected: F) -> F {
    if !matches!(
        detected,
        F::PlainText | F::Csv | F::Tsv | F::Json | F::Xml | F::Html
    ) {
        return detected;
    }
    match filename
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("json")
            if serde_json::from_slice::<serde_json::Value>(
                bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes),
            )
            .is_ok() =>
        {
            F::Json
        }
        // These extensions select a stricter parser below. They cannot
        // override a recognized binary signature or a structured text type.
        Some("csv") if detected == F::PlainText => F::Csv,
        Some("tsv") if detected == F::PlainText => F::Tsv,
        _ => detected,
    }
}

fn package(bytes: Arc<[u8]>) -> Result<Archive, &'static str> {
    let archive = Archive::new(bytes).map_err(|_| "invalid_structure")?;
    let mut names = HashSet::new();
    let mut total = 0usize;
    if archive.entries().len() > 8192 {
        return Err("package_limits");
    }
    for entry in archive.entries() {
        let name = entry.name.trim_end_matches('/');
        total = total.checked_add(entry.size).ok_or("package_limits")?;
        if total > MAX_ZIP_TOTAL || entry.name == "mimetype" && entry.size > 256 {
            return Err("package_limits");
        }
        if name.is_empty()
            || name.contains(['\\', ':', '\0'])
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
            || !names.insert(name.to_ascii_lowercase())
        {
            return Err("invalid_structure");
        }
        if entry.meta.flags & 1 != 0 {
            return Err("encrypted_content");
        }
        let lower = name.to_ascii_lowercase();
        if lower.contains("vbaproject")
            || lower.contains("/activex/")
            || lower.contains("/embeddings/")
            || lower.starts_with("scripts/")
            || lower.starts_with("basic/")
        {
            return Err("active_content");
        }
    }
    Ok(archive)
}

fn xml_part(archive: &Archive, name: &str) -> Result<Vec<u8>, &'static str> {
    let entry = archive
        .entries()
        .iter()
        .find(|entry| entry.name == name)
        .ok_or("invalid_structure")?;
    if entry.size > MAX_XML {
        return Err("package_limits");
    }
    archive.read(entry).map_err(|_| "invalid_structure")
}

fn xml(bytes: &[u8]) -> Result<roxmltree::Document<'_>, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| "invalid_structure")?;
    roxmltree::Document::parse(text).map_err(|_| "invalid_structure")
}

fn check_ooxml_links(archive: &Archive) -> Result<(), &'static str> {
    const RELS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    for entry in archive.entries() {
        let path = entry.name.to_ascii_lowercase();
        if path.starts_with("xl/externallinks/")
            || path == "xl/connections.xml"
            || path.starts_with("xl/querytables/")
        {
            return Err("external_content");
        }
        if !path.ends_with(".rels") {
            continue;
        }
        if entry.size > MAX_XML {
            return Err("package_limits");
        }
        let bytes = archive.read(entry).map_err(|_| "invalid_structure")?;
        let document = xml(&bytes)?;
        let root = document.root_element();
        if !root.has_tag_name((RELS_NS, "Relationships")) {
            return Err("invalid_structure");
        }
        for node in root.children().filter(|node| node.is_element()) {
            if !node.has_tag_name((RELS_NS, "Relationship")) {
                return Err("invalid_structure");
            }
            let target = node.attribute("Target").ok_or("invalid_structure")?.trim();
            if node
                .attribute("TargetMode")
                .is_some_and(|mode| mode.eq_ignore_ascii_case("External"))
                || target.starts_with("//")
                || target.contains('\\')
                || target
                    .split('/')
                    .next()
                    .is_some_and(|first| first.contains(':'))
            {
                return Err("external_content");
            }
        }
    }
    Ok(())
}

fn read_ooxml(
    archive: &Archive,
    format: F,
    hints: &mut RecipientHints,
) -> Result<(), &'static str> {
    use F::*;
    let (part, root, ns, media) = match format {
        Docx => (
            "word/document.xml",
            "document",
            "wordprocessingml",
            "wordprocessingml.document.main+xml",
        ),
        Xlsx => (
            "xl/workbook.xml",
            "workbook",
            "spreadsheetml",
            "spreadsheetml.sheet.main+xml",
        ),
        Pptx => (
            "ppt/presentation.xml",
            "presentation",
            "presentationml",
            "presentationml.presentation.main+xml",
        ),
        Vsdx => (
            "visio/document.xml",
            "VisioDocument",
            "",
            "visio.drawing.main+xml",
        ),
        _ => return Err("unsupported_format"),
    };
    check_ooxml_links(archive)?;
    let types_bytes = xml_part(archive, "[Content_Types].xml")?;
    let types = xml(&types_bytes)?;
    if types.root_element().tag_name().namespace()
        != Some("http://schemas.openxmlformats.org/package/2006/content-types")
    {
        return Err("invalid_structure");
    }
    if types
        .descendants()
        .filter_map(|n| n.attribute("ContentType"))
        .any(|mime| mime.to_ascii_lowercase().contains("macroenabled"))
    {
        return Err("active_content");
    }
    let mime_prefix = if format == Vsdx {
        "application/vnd.ms-"
    } else {
        "application/vnd.openxmlformats-officedocument."
    };
    if !types.descendants().any(|node| {
        node.has_tag_name("Override")
            && node.attribute("PartName").and_then(|p| p.strip_prefix('/')) == Some(part)
            && node
                .attribute("ContentType")
                .and_then(|mime| mime.strip_prefix(mime_prefix))
                == Some(media)
    }) {
        return Err("invalid_structure");
    }
    let bytes = xml_part(archive, part)?;
    let document = xml(&bytes)?;
    let tag = document.root_element().tag_name();
    let namespace_ok = tag.namespace().is_some_and(|uri| {
        if format == Vsdx {
            uri == "http://schemas.microsoft.com/office/visio/2012/main"
        } else {
            uri == format!("http://schemas.openxmlformats.org/{ns}/2006/main")
                || uri == format!("http://purl.oclc.org/ooxml/{ns}/main")
        }
    });
    if tag.name() != root || !namespace_ok {
        return Err("invalid_structure");
    }

    if format == Docx {
        for paragraph in document
            .descendants()
            .filter(|node| node.has_tag_name("p") && node.tag_name().namespace() == tag.namespace())
        {
            let line = paragraph
                .descendants()
                .filter(|node| node.has_tag_name("t"))
                .filter_map(|node| node.text())
                .collect::<String>();
            hints.lines([line.as_str()]);
        }
    }
    if format == Xlsx {
        read_xlsx_recipients(archive, hints)?;
    }
    if format == Pptx {
        for entry in archive
            .entries()
            .iter()
            .filter(|entry| numbered_part(&entry.name, "ppt/slides/slide"))
        {
            let bytes = xml_part(archive, &entry.name)?;
            let slide = xml(&bytes)?;
            for paragraph in slide.descendants().filter(|node| node.has_tag_name("p")) {
                let line = xml_text_runs(paragraph);
                hints.lines([line.as_str()]);
            }
        }
    }
    Ok(())
}

fn xml_text_runs(node: roxmltree::Node<'_, '_>) -> String {
    node.descendants()
        .filter(|node| node.has_tag_name("t"))
        .filter_map(|node| node.text())
        .collect()
}

fn numbered_part(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|name| name.strip_suffix(".xml"))
        .is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn read_xlsx_recipients(archive: &Archive, hints: &mut RecipientHints) -> Result<(), &'static str> {
    let mut strings = Vec::new();
    if archive
        .entries()
        .iter()
        .any(|entry| entry.name == "xl/sharedStrings.xml")
    {
        let bytes = xml_part(archive, "xl/sharedStrings.xml")?;
        let doc = xml(&bytes)?;
        strings.extend(
            doc.root_element()
                .children()
                .filter(|node| node.has_tag_name("si"))
                .map(xml_text_runs),
        );
    }
    for entry in archive
        .entries()
        .iter()
        .filter(|entry| numbered_part(&entry.name, "xl/worksheets/sheet"))
    {
        let bytes = xml_part(archive, &entry.name)?;
        let sheet = xml(&bytes)?;
        if !sheet.root_element().has_tag_name("worksheet") {
            return Err("invalid_structure");
        }
        for row in sheet.descendants().filter(|node| node.has_tag_name("row")) {
            let mut previous = None::<String>;
            for cell in row.children().filter(|node| node.has_tag_name("c")) {
                // Formulas and cached results aren't authoritative recipient fields.
                if cell.children().any(|node| node.has_tag_name("f")) {
                    previous = None;
                    continue;
                }
                let value = cell
                    .children()
                    .find(|node| node.has_tag_name("v"))
                    .and_then(|node| node.text())
                    .unwrap_or("");
                let text = match cell.attribute("t") {
                    Some("s") => value
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| strings.get(index))
                        .cloned()
                        .ok_or("invalid_structure")?,
                    Some("inlineStr") => xml_text_runs(cell),
                    _ => value.to_owned(),
                };
                hints.lines([text.as_str()]);
                if let Some(label) = previous.as_deref() {
                    hints.record(label, &text);
                }
                previous = Some(text);
            }
        }
    }
    Ok(())
}

fn is_text(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

fn check_pdf(data: &[u8]) -> Result<(), &'static str> {
    let mut pdf =
        PdfContainer::from_bytes(Arc::<[u8]>::from(data)).map_err(|_| "invalid_structure")?;
    if pdf.is_encrypted() {
        return Err("encrypted_content");
    }
    let (root, catalog) = pdf.catalog().map_err(|_| "invalid_structure")?;
    let mut walker = PdfInspection {
        pdf: &mut pdf,
        visited: HashSet::from([root]),
        remaining: 100_000,
    };
    walker.visit(CosObj::Dict(catalog), 0)
}

struct PdfInspection<'a> {
    pdf: &'a mut PdfContainer,
    visited: HashSet<ObjectId>,
    remaining: usize,
}

impl PdfInspection<'_> {
    fn visit(&mut self, object: CosObj, depth: usize) -> Result<(), &'static str> {
        if depth > 64 || self.remaining == 0 {
            return Err("pdf_limits");
        }
        self.remaining -= 1;
        match object {
            CosObj::Ref(id) if self.visited.insert(id) => {
                let object = self.pdf.resolve(id).map_err(|_| "invalid_structure")?;
                self.visit(object, depth + 1)?;
            }
            CosObj::Dict(dict) | CosObj::Stream { dict, .. } => {
                Self::check_dict(&dict)?;
                for (_, value) in dict.entries() {
                    self.visit(value.clone(), depth + 1)?;
                }
            }
            CosObj::Array(items) => {
                for item in items {
                    self.visit(item, depth + 1)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn check_dict(dict: &CosDict) -> Result<(), &'static str> {
        if dict.entries().iter().any(|(key, _)| {
            matches!(
                key.as_slice(),
                b"OpenAction"
                    | b"AA"
                    | b"AcroForm"
                    | b"XFA"
                    | b"JS"
                    | b"JavaScript"
                    | b"EF"
                    | b"AF"
                    | b"EmbeddedFiles"
                    | b"RichMediaContent"
                    | b"RichMediaSettings"
            )
        }) || dict.get_name(b"Type") == Some(b"Action")
            || (dict.get(b"A").is_some()
                && (dict.get(b"Subtype").is_some() || dict.get(b"Title").is_some()))
            || matches!(
                dict.get_name(b"S"),
                Some(
                    b"JavaScript"
                        | b"Launch"
                        | b"URI"
                        | b"GoToR"
                        | b"GoToE"
                        | b"SubmitForm"
                        | b"ImportData"
                        | b"Rendition"
                        | b"Movie"
                        | b"Sound"
                )
            )
            || matches!(
                dict.get_name(b"Subtype"),
                Some(b"FileAttachment" | b"RichMedia" | b"Screen" | b"3D")
            )
        {
            return Err("active_content");
        }
        Ok(())
    }
}

fn inspect_structure(
    data: &[u8],
    format: F,
    archive: Option<&Archive>,
    hints: &mut RecipientHints,
) -> Result<(), &'static str> {
    use F::*;
    match format {
        Docx | Xlsx | Pptx | Vsdx => read_ooxml(archive.ok_or("invalid_structure")?, format, hints),
        Odt | Ods | Odp | Hwpx | Epub => {
            let archive = archive.ok_or("invalid_structure")?;
            let (path, tag) = match format {
                Odt | Ods | Odp => ("content.xml", "document-content"),
                Hwpx => ("Contents/header.xml", "head"),
                Epub => ("META-INF/container.xml", "container"),
                _ => unreachable!(),
            };
            let bytes = xml_part(archive, path)?;
            let doc = xml(&bytes)?;
            if doc.root_element().tag_name().name() != tag {
                return Err("invalid_structure");
            }
            if format == Odt {
                for paragraph in doc.descendants().filter(|node| node.has_tag_name("p")) {
                    let line = paragraph
                        .descendants()
                        .filter(|node| node.is_text())
                        .filter_map(|node| node.text())
                        .collect::<String>();
                    hints.lines([line.as_str()]);
                }
            }
            Ok(())
        }
        Pdf => check_pdf(data),
        Json => {
            let body = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
            let value: serde_json::Value =
                serde_json::from_slice(body).map_err(|_| "invalid_structure")?;
            hints.json(&value);
            Ok(())
        }
        Xml => {
            let doc = xml(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))?;
            if doc
                .root_element()
                .tag_name()
                .namespace()
                .is_some_and(|namespace| {
                    matches!(
                        namespace,
                        "http://www.w3.org/2000/svg" | "http://www.w3.org/1999/xhtml"
                    )
                })
                || doc.root_element().has_tag_name("svg")
                || doc.descendants().any(|node| {
                    node.pi()
                        .is_some_and(|instruction| instruction.target == "xml-stylesheet")
                })
            {
                return Err("active_content");
            }
            for node in doc
                .descendants()
                .filter(|node| node.has_tag_name("recipient"))
            {
                for (field, label) in [
                    ("did", "recipient_did"),
                    ("corporate_number", "recipient_corporate_number"),
                    ("alias", "recipient_alias"),
                    ("name", "recipient_name"),
                ] {
                    if let Some(value) = node
                        .children()
                        .find(|child| child.has_tag_name(field))
                        .and_then(|child| child.text())
                    {
                        hints.record(label, value);
                    }
                }
            }
            Ok(())
        }
        PlainText | Csv | Tsv => {
            let (text, encoding) =
                crate::csv::decode_with_original_encoding(data).map_err(|_| "invalid_structure")?;
            if !is_text(&text) {
                return Err("invalid_structure");
            }
            hints.lines(text.lines());
            if format == PlainText {
                let mut lines = text.lines();
                if lines.next() == Some("---") {
                    let mut yaml = String::new();
                    for line in lines {
                        if line == "---" {
                            if let Ok(metadata) = serde_saphyr::from_str(&yaml) {
                                hints.json(&metadata);
                            }
                            break;
                        }
                        if yaml.len().saturating_add(line.len()) >= 64 * 1024 {
                            break;
                        }
                        yaml.push_str(line);
                        yaml.push('\n');
                    }
                }
            }
            if matches!(format, Csv | Tsv) {
                let delimiter = if format == Csv { ',' } else { '\t' };
                let rows = crate::csv::raw_csv_records(data, encoding, delimiter)
                    .map_err(|_| "invalid_structure")?;
                if rows.first().is_none_or(|row| row.fields.len() < 2) {
                    return Err("invalid_structure");
                }
                for row in crate::csv::parse_with_delimiter(&text, delimiter) {
                    if let [label, value, ..] = row.as_slice() {
                        hints.record(label, value);
                    }
                }
            }
            Ok(())
        }
        Png | Jpeg | Tiff => {
            let kind = match format {
                Png => image::ImageFormat::Png,
                Jpeg => image::ImageFormat::Jpeg,
                _ => image::ImageFormat::Tiff,
            };
            let mut reader = image::ImageReader::with_format(std::io::Cursor::new(data), kind);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(10_000);
            limits.max_image_height = Some(10_000);
            limits.max_alloc = Some(64 * 1024 * 1024);
            reader.limits(limits);
            reader.decode().map(|_| ()).map_err(|_| "invalid_structure")
        }
        EncryptedOoxml => Err("encrypted_content"),
        _ => Err("unsupported_format"),
    }
}

fn mime_for(format: F, filename: &str) -> Option<&'static str> {
    use F::*;
    Some(match format {
        Docx => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Pptx => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Vsdx => "application/vnd.ms-visio.drawing",
        Odt => "application/vnd.oasis.opendocument.text",
        Ods => "application/vnd.oasis.opendocument.spreadsheet",
        Odp => "application/vnd.oasis.opendocument.presentation",
        Hwpx => "application/vnd.hancom.hwpx",
        Epub => "application/epub+zip",
        Pdf => "application/pdf",
        Json => "application/json",
        Xml => "application/xml",
        Csv => "text/csv",
        Tsv => "text/tab-separated-values",
        PlainText
            if filename.to_ascii_lowercase().ends_with(".md")
                || filename.to_ascii_lowercase().ends_with(".markdown") =>
        {
            "text/markdown"
        }
        PlainText => "text/plain",
        Png => "image/png",
        Jpeg => "image/jpeg",
        Tiff => "image/tiff",
        _ => return None,
    })
}

fn agrees(declared: &str, actual: &str) -> bool {
    let mime = declared
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(mime.as_str(), "" | "application/octet-stream")
        || mime == actual
        || matches!(
            (mime.as_str(), actual),
            ("text/xml", "application/xml")
                | (
                    "text/plain",
                    "text/markdown" | "text/csv" | "text/tab-separated-values"
                )
                | ("application/haansofthwpx", "application/vnd.hancom.hwpx")
        )
}

/// Detect by bytes first, then check bounded structure and compare claims.
pub fn inspect(data: &[u8], filename: &str, declared_mime: &str) -> DeliveryDocumentCheck {
    let mut result = DeliveryDocumentCheck {
        detected: None,
        mime_type: None,
        rejection: None,
        recipients: RecipientHints::default(),
    };
    let outcome = (|| {
        if data.is_empty() || data.len() > MAX_BYTES {
            return Err("file_size");
        }
        let archive = if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") {
            Some(package(Arc::from(data))?)
        } else {
            None
        };
        let detected = text_format(data, filename, sniff_format(data, None).format);
        result.detected = Some(detected);
        if detected == F::Html {
            return Err("active_content");
        }
        result.mime_type = mime_for(detected, filename);
        if let Some((_, ext)) = filename.rsplit_once('.') {
            if ext.is_empty()
                || !detected
                    .expected_extensions()
                    .iter()
                    .any(|expected| expected.eq_ignore_ascii_case(ext))
            {
                return Err("extension_mismatch");
            }
        }
        let mime = result.mime_type.ok_or(if detected == F::EncryptedOoxml {
            "encrypted_content"
        } else {
            "unsupported_format"
        })?;
        if !agrees(declared_mime, mime) {
            return Err("mime_mismatch");
        }
        inspect_structure(data, detected, archive.as_ref(), &mut result.recipients)
    })();
    result.rejection = outcome.err();
    result
}

/// Serialize checks for clients that use the WebAssembly interface.
pub fn inspect_json(
    data: &[u8],
    filename: &str,
    declared_mime: &str,
) -> Result<String, serde_json::Error> {
    serde_json::to_string(&inspect(data, filename, declared_mime))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    fn zip(parts: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = Writer::new();
        for (name, data) in parts {
            writer.add(name, EntryMeta::default(), data).unwrap();
        }
        writer.finish().unwrap()
    }

    #[test]
    fn detects_claim_mismatches_and_truncated_files() {
        assert_eq!(
            inspect(b"regular text", "proof.pdf", "application/pdf").rejection,
            Some("extension_mismatch")
        );
        assert_eq!(
            inspect(b"%PDF-1.7\n", "proof.pdf", "application/pdf").rejection,
            Some("invalid_structure")
        );
        assert_eq!(
            inspect(b"{\"recipient\":{}}", "record.json", "image/png").rejection,
            Some("mime_mismatch")
        );
        assert_eq!(
            inspect(b"\x89PNG\r\n\x1a\n", "image.png", "image/png").rejection,
            Some("invalid_structure")
        );
        assert_eq!(
            inspect(
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
                "active.svg",
                ""
            )
            .rejection,
            Some("active_content")
        );
    }

    #[test]
    fn extracts_recipient_hints_without_choosing_between_conflicts() {
        let markdown = "宛先法人番号：8000012010038\n宛先：第一組織\n送付先：第二組織";
        let result = inspect(markdown.as_bytes(), "letter.md", "text/markdown");
        assert_eq!(result.rejection, None);
        assert_eq!(result.recipients.corporate_number, ["8000012010038"]);
        assert_eq!(result.recipients.name, ["第一組織", "第二組織"]);
        let json =
            br#"{"recipient_did":"did:jwk:one","recipient":{"did":"did:jwk:two","name":"Two"}}"#;
        let result = inspect(json, "letter.json", "application/octet-stream");
        assert_eq!(result.rejection, None);
        assert_eq!(result.recipients.did, ["did:jwk:one", "did:jwk:two"]);
    }

    #[test]
    fn validates_ooxml_main_part_and_rejects_active_package() {
        let types = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
        let body = "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>宛先：</w:t></w:r><w:r><w:t>第一組織</w:t></w:r></w:p></w:body></w:document>";
        let bytes = zip(&[
            ("[Content_Types].xml", types),
            ("word/document.xml", body.as_bytes()),
        ]);
        let checked = inspect(&bytes, "letter.docx", "application/octet-stream");
        assert_eq!(checked.rejection, None);
        assert_eq!(checked.recipients.name, ["第一組織"]);

        let fake = zip(&[
            ("[Content_Types].xml", types),
            ("word/other.xml", b"<document/>"),
        ]);
        assert_eq!(
            inspect(&fake, "letter.docx", "").rejection,
            Some("invalid_structure")
        );

        let active = zip(&[
            ("[Content_Types].xml", types),
            ("word/document.xml", body.as_bytes()),
            ("word/vbaProject.bin", b"fixture"),
        ]);
        assert_eq!(
            inspect(&active, "letter.docx", "").rejection,
            Some("active_content")
        );
    }

    #[test]
    fn xlsx_reads_recipient_from_cells_and_ignores_unreferenced_shared_strings() {
        let types = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#;
        let workbook =
            br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#;
        let strings = "<sst><si><t>宛先法人番号</t></si><si><t>宛先：未使用</t></si></sst>";
        let sheet = br#"<worksheet><sheetData><row><c r="A1" t="s"><v>0</v></c><c r="B1"><v>8000012010038</v></c></row></sheetData></worksheet>"#;
        let bytes = zip(&[
            ("[Content_Types].xml", types),
            ("xl/workbook.xml", workbook),
            ("xl/sharedStrings.xml", strings.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet),
        ]);
        let checked = inspect(&bytes, "letter.xlsx", "");
        assert_eq!(checked.rejection, None);
        assert_eq!(checked.recipients.corporate_number, ["8000012010038"]);
        assert!(checked.recipients.name.is_empty());
    }

    #[test]
    fn holds_office_document_with_external_relationship() {
        let types = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
        let document = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#;
        let relationships = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" TargetMode="External" Target="https://example.invalid/image.png"/></Relationships>"#;
        let bytes = zip(&[
            ("[Content_Types].xml", types),
            ("word/document.xml", document),
            ("word/_rels/document.xml.rels", relationships),
        ]);
        assert_eq!(
            inspect(&bytes, "linked.docx", "").rejection,
            Some("external_content")
        );
    }

    fn pdf_with_annotation(annotation: &str) -> Vec<u8> {
        use std::fmt::Write as _;
        let mut pdf = String::from("%PDF-1.7\n");
        let mut offsets = Vec::new();
        for (index, object) in [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [4 0 R] >>",
            annotation,
        ]
        .iter()
        .enumerate()
        {
            offsets.push(pdf.len());
            writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1).unwrap();
        }
        let xref = pdf.len();
        pdf.push_str("xref\n0 5\n0000000000 65535 f \n");
        for offset in offsets {
            writeln!(pdf, "{offset:010} 00000 n ").unwrap();
        }
        writeln!(
            pdf,
            "trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
        )
        .unwrap();
        pdf.into_bytes()
    }

    #[test]
    fn checks_pdf_actions_below_catalog_without_looping_on_page_parents() {
        let passive = pdf_with_annotation("<< /Subtype /Text /Rect [1 1 10 10] >>");
        assert_eq!(
            inspect(&passive, "note.pdf", "application/pdf").rejection,
            None
        );
        let active = pdf_with_annotation(
            "<< /Subtype /Link /Rect [1 1 10 10] /A << /S /URI /URI (https://example.invalid/) >> >>",
        );
        assert_eq!(
            inspect(&active, "linked.pdf", "application/pdf").rejection,
            Some("active_content")
        );
    }
}
