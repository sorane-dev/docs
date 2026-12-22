// SPDX-License-Identifier: AGPL-3.0-only
//! XML input handling for Docs formats. Keep the `sorane-gov-xml` calls here so
//! format readers retain their decoding, DOCTYPE and parser-limit policies.

use std::borrow::Cow;

use sorane_format_kit::decode_text_auto;
use sorane_gov_xml::xml_util;

use crate::Error;

pub(crate) const DEFAULT_MAX_XML_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const DEFAULT_MAX_XML_NODES: u32 = 2_000_000;

pub(crate) fn looks_like_xml(data: &[u8]) -> bool {
    let head = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    head.iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| b == b'<')
}

/// Decode XML using its BOM or declaration, with legacy ISO-2022-JP auto-detection.
pub(crate) fn decode_xml_bytes(data: &[u8]) -> String {
    let mut text = xml_util::decode_xml_bytes(data);
    // An undeclared ISO-2022-JP stream is also valid UTF-8 until its escape sequences
    // are interpreted. Preserve the existing preview fallback for those streams.
    if text.contains('\u{1b}') && std::str::from_utf8(data).is_ok() {
        text = decode_text_auto(data);
    }
    let bom_bytes = text.len() - text.trim_start_matches('\u{feff}').len();
    text.drain(..bom_bytes);
    text
}

/// Decode at most `max_bytes` prefix for fast format sniffing without decoding multi-megabyte bodies.
pub(crate) fn xml_sniff_head(data: &[u8], max_bytes: usize) -> String {
    let slice = &data[..data.len().min(max_bytes)];
    decode_xml_bytes(slice)
}

/// Strip an external-only DOCTYPE before parsing formats that allow one.
pub(crate) fn strip_external_doctype(text: &str) -> Cow<'_, str> {
    xml_util::strip_external_doctype(text)
}

/// Parse XML with byte-size and node-count budgets (and DTD disabled).
pub(crate) fn parse_xml_bounded<'a>(
    text: &'a str,
    label: &str,
    max_bytes: usize,
    nodes_limit: u32,
) -> Result<roxmltree::Document<'a>, Error> {
    if text.len() > max_bytes {
        return Err(Error::new(format!(
            "{label} exceeds maximum size ({max_bytes} bytes)"
        )));
    }
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit,
            ..Default::default()
        },
    )
    .map_err(|e| Error::new(format!("Invalid {label}: {e}")))
}

/// Collect and whitespace-normalize all descendant text nodes of an XML element.
pub(crate) fn collect_xml_text(node: roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    for desc in node.descendants().filter(|n| n.is_text()) {
        if let Some(t) = desc.text() {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(trimmed);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{decode_xml_bytes, parse_xml_bounded, strip_external_doctype};

    #[test]
    fn decodes_declared_cp932_and_undeclared_iso_2022_jp() {
        let declared = "<?xml version=\"1.0\" encoding = 'CP932'?><sample>ﾂｩ</sample>";
        let (encoded, _, errors) = encoding_rs::SHIFT_JIS.encode(declared);
        assert!(!errors);
        assert!(std::str::from_utf8(&encoded).is_ok());
        assert_eq!(decode_xml_bytes(&encoded), declared);

        let undeclared = "<文書>日本語</文書>";
        let (encoded, _, errors) = encoding_rs::ISO_2022_JP.encode(undeclared);
        assert!(!errors);
        assert_eq!(decode_xml_bytes(&encoded), undeclared);
    }

    #[test]
    fn strips_external_doctype_without_interpreting_internal_subsets() {
        let prologue =
            r#"<!-- <!DOCTYPE ignored> --><!DOCTYPE 文書 SYSTEM "sample>name.dtd"><文書/>"#;
        let cleaned = strip_external_doctype(prologue);
        let doc = parse_xml_bounded(&cleaned, "XML", 1024, 16).unwrap();
        assert_eq!(doc.root_element().tag_name().name(), "文書");

        let subset = r#"<!DOCTYPE 文書 [<!ENTITY sample "文書">]><文書>&sample;</文書>"#;
        let cleaned = strip_external_doctype(subset);
        assert_eq!(cleaned, subset);
        assert!(parse_xml_bounded(&cleaned, "XML", 1024, 16).is_err());
    }

    #[test]
    fn applies_the_callers_byte_and_node_budgets() {
        let xml = "<文書><項目/></文書>";
        assert!(parse_xml_bounded(xml, "XML", xml.len(), 16).is_ok());
        assert!(parse_xml_bounded(xml, "XML", xml.len() - 1, 16).is_err());
        assert!(parse_xml_bounded(xml, "XML", xml.len(), 1).is_err());
    }
}
