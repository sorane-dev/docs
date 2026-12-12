// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Addition of document AI disclosure to an existing PDF XMP packet.

use crate::{
    CosDict, CosObj, Error, PdfContainer, Result, StreamData, xref::decode_stream_bytes_with_limit,
};
use std::ops::Range;

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const IPTC: &str = "http://iptc.org/std/Iptc4xmpExt/2008-02-29/";
const DOCS: &str = "https://docs.sorane.dev/ns/ai-disclosure/1.0/";
const EXTENSION: &str = "http://www.aiim.org/pdfa/ns/extension/";
const METADATA_LIMIT: usize = 1024 * 1024;

/// Add the validated source URI and optional disclosure fields. Existing XMP
/// (including PDF/A and PDF/UA identification) stays in the same packet.
pub fn add_ai_disclosure(
    pdf: &mut PdfContainer,
    uri: &str,
    note: Option<&str>,
    systems_json: Option<&str>,
    label: Option<&str>,
    archival: bool,
) -> Result<()> {
    let (catalog_id, mut catalog) = pdf.catalog()?;
    let existing = match catalog.get(b"Metadata") {
        None => format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="{RDF}"></rdf:RDF></x:xmpmeta>"#
        ),
        Some(obj) => {
            let CosObj::Stream { dict, data } = pdf.deref(obj)? else {
                return Err(Error::new("catalog /Metadata is not a stream"));
            };
            let bytes =
                decode_stream_bytes_with_limit(&dict, &data, pdf.raw_bytes(), METADATA_LIMIT)?;
            String::from_utf8(bytes).map_err(|_| Error::new("XMP must be UTF-8"))?
        }
    };
    let mut xml = existing
        .strip_prefix('\u{feff}')
        .unwrap_or(&existing)
        .to_owned();
    let document =
        roxmltree::Document::parse(&xml).map_err(|e| Error::new(format!("invalid XMP: {e}")))?;
    let rdf = document
        .descendants()
        .find(|n| n.has_tag_name((RDF, "RDF")))
        .ok_or_else(|| Error::new("XMP is missing rdf:RDF"))?;
    let details: Vec<_> = [
        ("aiDisclosureNote", note, "Description of the role of AI"),
        ("aiSystems", systems_json, "AI systems as a JSON array"),
        ("euAiLabel", label, "Declared AI disclosure label"),
    ]
    .into_iter()
    .filter_map(|(key, value, description)| value.map(|v| (key, v, description)))
    .collect();

    let mut disclosure = format!(
        r#"<rdf:Description xmlns:rdf="{RDF}" rdf:about="" xmlns:Iptc4xmpExt="{IPTC}" xmlns:soraneAI="{DOCS}">
<Iptc4xmpExt:DigitalSourceType rdf:resource="{}"/>"#,
        escape(uri),
    );
    for (key, value, _) in &details {
        disclosure.push_str(&format!(
            "<soraneAI:{key}>{}</soraneAI:{key}>",
            escape(value)
        ));
    }
    disclosure.push_str("</rdf:Description>");

    let mut insertion = Vec::new();
    if archival {
        let mut schemas = schema(
            "IPTC Extension",
            IPTC,
            "Iptc4xmpExt",
            [("DigitalSourceType", "URI", "IPTC Digital Source Type")],
        );
        if !details.is_empty() {
            schemas.push_str(&schema(
                "Sorane Docs AI disclosure",
                DOCS,
                "soraneAI",
                details
                    .iter()
                    .map(|&(key, _, description)| (key, "Text", description)),
            ));
        }
        if let Some(bag) = rdf
            .descendants()
            .find(|n| n.has_tag_name((EXTENSION, "schemas")))
            .and_then(|n| n.children().find(|c| c.has_tag_name((RDF, "Bag"))))
        {
            insertion.push(append_children(&xml, bag, schemas)?);
        } else {
            let extension = format!(
                r#"<rdf:Description xmlns:rdf="{RDF}" rdf:about="" xmlns:pdfaExtension="{EXTENSION}"><pdfaExtension:schemas><rdf:Bag>{schemas}</rdf:Bag></pdfaExtension:schemas></rdf:Description>"#
            );
            disclosure.push_str(&extension);
        }
    }
    insertion.push(append_children(&xml, rdf, disclosure)?);
    insertion.sort_by(|a, b| b.0.start.cmp(&a.0.start));
    for (range, value) in insertion {
        xml.replace_range(range, &value);
    }
    roxmltree::Document::parse(&xml)
        .map_err(|e| Error::new(format!("invalid augmented XMP: {e}")))?;
    let bytes = xml.into_bytes();
    let mut dict = CosDict::new();
    dict.set(b"Type", CosObj::Name(b"Metadata".to_vec()));
    dict.set(b"Subtype", CosObj::Name(b"XML".to_vec()));
    dict.set(b"Length", CosObj::Int(bytes.len() as i64));
    let id = pdf.alloc_object(CosObj::Stream {
        dict,
        data: StreamData::Owned {
            bytes,
            encoded: false,
        },
    });
    catalog.set(b"Metadata", CosObj::Ref(id));
    pdf.set_object(catalog_id, CosObj::Dict(catalog));
    Ok(())
}

fn append_children(
    xml: &str,
    node: roxmltree::Node<'_, '_>,
    value: String,
) -> Result<(Range<usize>, String)> {
    let range = node.range();
    let element = &xml[range.clone()];
    if element.ends_with("/>") {
        let tag = element[1..]
            .split(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .next()
            .ok_or_else(|| Error::new("XMP element has no name"))?;
        return Ok((range.end - 2..range.end, format!(">{value}</{tag}>")));
    }
    let end = element
        .rfind("</")
        .ok_or_else(|| Error::new("XMP element has no closing tag"))?
        + range.start;
    Ok((end..end, value))
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn schema<'a>(
    title: &str,
    namespace: &str,
    prefix: &str,
    properties: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
) -> String {
    let mut entry = format!(
        r#"<rdf:li xmlns:rdf="{RDF}" rdf:parseType="Resource" xmlns:pdfaSchema="http://www.aiim.org/pdfa/ns/schema#" xmlns:pdfaProperty="http://www.aiim.org/pdfa/ns/property#"><pdfaSchema:schema>{title}</pdfaSchema:schema><pdfaSchema:namespaceURI>{namespace}</pdfaSchema:namespaceURI><pdfaSchema:prefix>{prefix}</pdfaSchema:prefix><pdfaSchema:property><rdf:Seq>"#
    );
    for (name, kind, description) in properties {
        entry.push_str(&format!(r#"<rdf:li rdf:parseType="Resource"><pdfaProperty:name>{name}</pdfaProperty:name><pdfaProperty:valueType>{kind}</pdfaProperty:valueType><pdfaProperty:category>external</pdfaProperty:category><pdfaProperty:description>{description}</pdfaProperty:description></rdf:li>"#));
    }
    entry.push_str("</rdf:Seq></pdfaSchema:property></rdf:li>");
    entry
}
