// SPDX-License-Identifier: AGPL-3.0-only
//! Unified read-only Markdown extraction across supported document formats.
//!
//! Format recognition and conversion for the extended formats live in
//! [`crate::format_registry`]. This module keeps the JTD guard (see the comment
//! in `extract_to_markdown`), the unmatched-ZIP error, and the Office/PDF
//! fallback through [`crate::open`].

use crate::{Error, format_registry, markdown::export_presentation_to_markdown};

pub use crate::format_registry::ExtractedMarkdown;

pub fn extract_to_markdown(extension: Option<&str>, data: &[u8]) -> Result<ExtractedMarkdown, Error> {
    let ext = extension.map(str::to_ascii_lowercase);

    if matches!(ext.as_deref(), Some("jtd" | "jtt" | "jttc")) {
        // JTD parsing lives in ibis-jtd, which itself depends on this crate's
        // Error and model types, so it cannot be called from here. Callers
        // that can depend on both crates route JTD through ibis_jtd::read
        // plus markdown::export_presentation_to_markdown (as the doc-service
        // extract tool does), the same split as ibis_formats::read.
        return Err(Error::new(crate::JTD_MESSAGE));
    }

    if let Some(extracted) = format_registry::extract_registered(ext.as_deref(), data)? {
        return Ok(extracted);
    }

    if ext.as_deref() == Some("xml")
        && data
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(data)
            .iter()
            .copied()
            .find(|byte| !byte.is_ascii_whitespace())
            == Some(b'<')
    {
        let markdown = crate::structured_preview::to_markdown("xml", data)?;
        return Ok(ExtractedMarkdown {
            format: "xml",
            markdown,
            page_count: None,
        });
    }

    if ext.as_deref() == Some("zip") {
        return Err(Error::new("ZIP archive does not match a supported extraction format"));
    }

    let opened = crate::open(data.to_vec())?;
    let format = match crate::Kind::of(&opened.presentation) {
        crate::Kind::Workbook => "workbook",
        crate::Kind::Document => "document",
        crate::Kind::Presentation => "presentation",
        crate::Kind::Pdf => "pdf",
        crate::Kind::Diagram => "diagram",
    };
    let page_count = if format == "presentation" {
        Some(opened.presentation.slides.len())
    } else {
        None
    };
    let markdown = export_presentation_to_markdown(&opened.presentation)?;
    Ok(ExtractedMarkdown {
        format,
        markdown,
        page_count,
    })
}

/// Renders an extended/engineering/DTP/GIS/CAD/BIM/PIM/3D format to SVG if supported.
pub fn export_svg(extension: Option<&str>, data: &[u8]) -> Result<Option<String>, Error> {
    let ext = extension.map(str::to_ascii_lowercase);
    format_registry::export_svg(ext.as_deref(), data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_markdown_csv_and_blank_ooxml() {
        let md = extract_to_markdown(Some("md"), b"# Title\n\nBody\n").unwrap();
        assert_eq!(md.format, "markdown");
        assert!(md.markdown.contains("# Title"));

        let csv = extract_to_markdown(Some("csv"), b"code,name\nA01,Tokyo\n").unwrap();
        assert_eq!(csv.format, "workbook");
        assert!(csv.markdown.contains("A01"));

        let docx = crate::blank_file(crate::Kind::Document).unwrap();
        let doc_res = extract_to_markdown(Some("docx"), &docx).unwrap();
        assert_eq!(doc_res.format, "document");

        assert!(extract_to_markdown(Some("jtd"), b"not a jtd").is_err());
    }
}
