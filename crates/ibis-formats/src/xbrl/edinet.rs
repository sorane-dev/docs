// SPDX-License-Identifier: AGPL-3.0-only
//! Import the normalized PublicDoc instances named by an EDINET disclosure manifest.

mod inline;
mod markdown;
pub use markdown::{
    MarkdownReport, is_statement_markdown, render_statement_markdown,
    statement_chart_concepts, statement_markdown,
};
mod statement;
pub use statement::open_statement_workbook;
mod taxonomy;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ibis_ooxml::zip::{Archive, Entry, crc32};
use roxmltree::{Document, Node};

use crate::structured_preview::{Preview, PreviewBlock, PreviewSummary, TableCellValue, ValueKind};
use crate::{Error, Opened};

const MANIFEST: &str = "XBRL/PublicDoc/manifest_PublicDoc.xml";
const MANIFEST_NS: &str = "http://disclosure.edinet-fsa.go.jp/2013/manifest";
const INSTANCE_NS: &str = "http://www.xbrl.org/2003/instance";
const DIMENSIONS_NS: &str = "http://xbrl.org/2006/xbrldi";
const LINK_NS: &str = "http://www.xbrl.org/2003/linkbase";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";
const XSI_NS: &str = "http://www.w3.org/2001/XMLSchema-instance";
const MAX_INSTANCE_BYTES: usize = 24 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;

type Rows = Vec<Vec<TableCellValue>>;

/// Open the report as a new workbook. Other ZIPs fall through to their own importers.
pub fn open_workbook(data: &[u8]) -> Result<Option<Opened>, Error> {
    open_workbook_with_taxonomy(data, None)
}

/// Add standard Japanese labels from a user-supplied FSA taxonomy ZIP.
pub fn open_workbook_with_taxonomy(
    data: &[u8],
    taxonomy: Option<&[u8]>,
) -> Result<Option<Opened>, Error> {
    let Some(archive) = open_archive(data) else {
        return Ok(None);
    };
    let Some((members, manifest_bytes)) = public_members(&archive)? else {
        return Ok(None);
    };
    let manifest = parse(&manifest_bytes)?;
    let root = manifest.root_element();
    if !root.has_tag_name((MANIFEST_NS, "manifest")) {
        return Err(Error::new("Invalid EDINET PublicDoc manifest namespace"));
    }
    let mut taxonomy = taxonomy.map(taxonomy::Labels::new).transpose()?;
    let mut declared = BTreeSet::new();
    let mut total_bytes = 0usize;
    let mut report = ReportRows::default();
    for listed in public_instances(root) {
        let filename = attr(listed, "preferredFilename");
        if filename.len() <= 5
            || !filename.ends_with(".xbrl")
            || !filename
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
            || !declared.insert(filename)
        {
            return Err(Error::new(
                "Invalid or duplicate EDINET PublicDoc instance name",
            ));
        }
        let path = format!("XBRL/PublicDoc/{filename}");
        let Some(entry) = members.get(path.as_str()) else {
            let parsed = inline::read(
                &archive,
                &members,
                listed,
                filename,
                &mut total_bytes,
                taxonomy.as_mut(),
            )?;
            report
                .index
                .push(row([filename, attr(listed, "id"), &parsed.schema_refs]));
            report.facts.extend(parsed.facts);
            report.contexts.extend(parsed.contexts);
            report.units.extend(parsed.units);
            check_rows(&report.facts, &report.contexts, &report.units)?;
            continue;
        };
        budget(&mut total_bytes, entry.size)?;
        let bytes = read_entry(&archive, entry, MAX_INSTANCE_BYTES)?;
        report.add_instance(filename, attr(listed, "id"), &bytes, taxonomy.as_mut())?;
    }
    report.open("EDINET").map(Some)
}

/// Open a standalone XBRL instance using the same tables as disclosure ZIPs.
pub(super) fn open_instance_workbook(filename: &str, data: &[u8]) -> Result<Opened, Error> {
    let mut report = ReportRows::default();
    if data.len() > MAX_INSTANCE_BYTES {
        return Err(Error::new("XBRL instance exceeds the import size limit"));
    }
    report.add_instance(filename, "", data, None)?;
    report.open("XBRL")
}

#[derive(Default)]
struct ReportRows {
    index: Rows,
    facts: Rows,
    contexts: Rows,
    units: Rows,
}

impl ReportRows {
    fn add_instance(
        &mut self,
        filename: &str,
        manifest_id: &str,
        bytes: &[u8],
        mut taxonomy: Option<&mut taxonomy::Labels>,
    ) -> Result<(), Error> {
        let document = parse(bytes)?;
        let root = document.root_element();
        if !root.has_tag_name((INSTANCE_NS, "xbrl")) {
            return Err(Error::new(format!("Invalid XBRL instance: {filename}")));
        }
        let schema_refs = root
            .children()
            .filter(|node| node.has_tag_name((LINK_NS, "schemaRef")))
            .filter_map(|node| node.attribute((XLINK_NS, "href")))
            .collect::<Vec<_>>()
            .join("\n");
        self.index.push(row([filename, manifest_id, &schema_refs]));
        for node in root.children().filter(Node::is_element) {
            if node.has_tag_name((INSTANCE_NS, "context")) {
                self.contexts.push(context_row(filename, node));
            } else if node.has_tag_name((INSTANCE_NS, "unit")) {
                self.units.push(unit_row(filename, node));
            } else if let Some(context) = node.attribute("contextRef") {
                let tag = node.tag_name();
                let namespace = tag.namespace().unwrap_or_default();
                let label = match taxonomy.as_mut() {
                    Some(taxonomy) => taxonomy.label(namespace, tag.name())?,
                    None => "",
                };
                let value = if node.children().any(|child| child.is_element()) {
                    xml_source(node).to_owned()
                } else {
                    node.children()
                        .filter(Node::is_text)
                        .filter_map(|part| part.text())
                        .collect::<String>()
                };
                self.facts.push(row([
                    filename,
                    namespace,
                    tag.name(),
                    label,
                    context,
                    attr(node, "unitRef"),
                    attr(node, "decimals"),
                    attr(node, "precision"),
                    node.attribute((XSI_NS, "nil")).unwrap_or_default(),
                    &value,
                    "XBRL",
                    filename,
                ]));
            }
            check_rows(&self.facts, &self.contexts, &self.units)?;
        }
        Ok(())
    }

    fn open(self, format: &'static str) -> Result<Opened, Error> {
        let Self {
            index,
            facts,
            contexts,
            units,
        } = self;
        if facts.is_empty() {
            return Err(Error::new("No XBRL facts were found"));
        }
        crate::structured_preview::preview_to_workbook(&Preview {
            format,
            fields: Vec::new(),
            credential: None,
            summary: PreviewSummary::default(),
            blocks: vec![
                table(
                    format,
                    ["Instance", "Manifest ID", "Schema reference"],
                    index,
                ),
                table(
                    "Facts",
                    [
                        "Instance",
                        "Namespace",
                        "Concept",
                        "Japanese label",
                        "Context",
                        "Unit",
                        "Decimals",
                        "Precision",
                        "Nil",
                        "Value",
                        "Representation",
                        "Source",
                    ],
                    facts,
                ),
                table(
                    "Contexts",
                    [
                        "Instance",
                        "Context",
                        "Entity",
                        "Start",
                        "End",
                        "Instant",
                        "Dimensions",
                    ],
                    contexts,
                ),
                table("Units", ["Instance", "Unit", "Measures"], units),
            ],
        })
        .map_err(Error::new)?
        .ok_or_else(|| Error::new("Cannot open XBRL workbook"))
    }
}

fn open_archive(data: &[u8]) -> Option<Archive> {
    data.starts_with(b"PK\x03\x04")
        .then(|| Archive::new(Arc::from(data)).ok())
        .flatten()
}

type Members<'a> = BTreeMap<&'a str, &'a Entry>;

fn public_members(archive: &Archive) -> Result<Option<(Members<'_>, Vec<u8>)>, Error> {
    let mut members = BTreeMap::new();
    let mut duplicate = false;
    for entry in archive
        .entries()
        .iter()
        .filter(|entry| entry.name.starts_with("XBRL/PublicDoc/"))
    {
        duplicate |= members.insert(entry.name.as_str(), entry).is_some();
    }
    let Some(manifest) = members.get(MANIFEST) else {
        return Ok(None);
    };
    if duplicate {
        return Err(Error::new("Duplicate EDINET PublicDoc ZIP member"));
    }
    let bytes = read_entry(archive, manifest, 1024 * 1024)?;
    Ok(Some((members, bytes)))
}

fn public_instances<'a, 'b>(root: Node<'a, 'b>) -> impl Iterator<Item = Node<'a, 'b>> {
    root.children()
        .filter(|node| node.has_tag_name((MANIFEST_NS, "list")))
        .flat_map(|list| list.children())
        .filter(|node| node.has_tag_name((MANIFEST_NS, "instance")))
        .filter(|node| node.attribute("type") == Some("PublicDoc"))
}

/// Read the visible report in manifest order. Use the HTML importer's native
/// text and tables without running or loading anything from the original pages.
pub fn open_inline_document(data: &[u8]) -> Result<Option<Opened>, Error> {
    let Some(archive) = open_archive(data) else {
        return Ok(None);
    };
    let Some((members, manifest_bytes)) = public_members(&archive)? else {
        return Ok(None);
    };
    let manifest = parse(&manifest_bytes)?;
    let root = manifest.root_element();
    if !root.has_tag_name((MANIFEST_NS, "manifest")) {
        return Err(Error::new("Invalid EDINET PublicDoc manifest namespace"));
    }
    let mut html = String::from("<html><head><title>EDINET</title></head><body>");
    let mut total = 0;
    for listed in public_instances(root) {
        for (_, bytes) in inline::read_pages(&archive, &members, listed, &mut total)? {
            let page = parse(&bytes)?;
            let root = page.root_element();
            let body = root
                .children()
                .find(|node| node.has_tag_name(("http://www.w3.org/1999/xhtml", "body")))
                .ok_or_else(|| Error::new("EDINET Inline XBRL page has no XHTML body"))?;
            write_visible_html(body, &mut html, 0)?;
        }
    }
    if total == 0 {
        return Ok(None);
    }
    html.push_str("</body></html>");
    crate::docx_convert::import_html(html.as_bytes()).map(Some)
}

fn write_visible_html(node: Node<'_, '_>, html: &mut String, depth: usize) -> Result<(), Error> {
    if depth > 96 || html.len() > MAX_INSTANCE_BYTES {
        return Err(Error::new(
            "EDINET document preview exceeds its rendering limit",
        ));
    }
    if node.is_text() {
        html.push_str(&crate::format_util::escape_xml(
            node.text().unwrap_or_default(),
        ));
        return Ok(());
    }
    if !node.is_element() {
        return Ok(());
    }
    let name = node.tag_name().name();
    if matches!(
        name,
        "script" | "style" | "iframe" | "object" | "header" | "hidden"
    ) || node.attribute("hidden").is_some()
        || node.attribute("style").is_some_and(|style| {
            style
                .split(';')
                .filter_map(|entry| entry.split_once(':'))
                .any(|(property, value)| {
                    property.trim().eq_ignore_ascii_case("display")
                        && value
                            .trim()
                            .trim_end_matches("!important")
                            .trim()
                            .eq_ignore_ascii_case("none")
                })
        })
    {
        return Ok(());
    }
    let supported = node.tag_name().namespace() == Some("http://www.w3.org/1999/xhtml")
        && matches!(
            name,
            "h1" | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "p"
                | "br"
                | "div"
                | "table"
                | "tr"
                | "th"
                | "td"
                | "strong"
                | "b"
                | "em"
                | "i"
                | "u"
                | "s"
                | "ul"
                | "ol"
                | "li"
        );
    if supported {
        html.push('<');
        html.push_str(name);
        html.push('>');
    }
    for child in node.children() {
        write_visible_html(child, html, depth + 1)?;
    }
    if supported && name != "br" {
        html.push_str("</");
        html.push_str(name);
        html.push('>');
    }
    Ok(())
}

fn budget(total: &mut usize, size: usize) -> Result<(), Error> {
    *total = total.saturating_add(size);
    if *total > MAX_INSTANCE_BYTES {
        return Err(Error::new(
            "EDINET PublicDoc instances exceed the import size limit",
        ));
    }
    Ok(())
}

fn check_rows(facts: &Rows, contexts: &Rows, units: &Rows) -> Result<(), Error> {
    if facts.len() + contexts.len() + units.len() > MAX_ROWS {
        return Err(Error::new("EDINET PublicDoc exceeds the import row limit"));
    }
    Ok(())
}

fn context_row(filename: &str, node: Node<'_, '_>) -> Vec<TableCellValue> {
    row([
        filename,
        attr(node, "id"),
        child_text(node, "identifier"),
        child_text(node, "startDate"),
        child_text(node, "endDate"),
        child_text(node, "instant"),
        &dimensions(node),
    ])
}

fn unit_row(filename: &str, node: Node<'_, '_>) -> Vec<TableCellValue> {
    row([filename, attr(node, "id"), &unit_measures(node)])
}

fn parse(bytes: &[u8]) -> Result<Document<'_>, Error> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::new("EDINET XML must be UTF-8"))?;
    Document::parse(text).map_err(|error| Error::new(format!("Invalid EDINET XML: {error}")))
}

fn read_entry(archive: &Archive, entry: &Entry, max: usize) -> Result<Vec<u8>, Error> {
    if entry.size > max || (entry.method == 0 && entry.compressed_size != entry.size) {
        return Err(Error::new(format!(
            "Invalid EDINET member size: {}",
            entry.name
        )));
    }
    let bytes = archive.read(entry)?;
    if crc32(&bytes) != entry.crc {
        return Err(Error::new(format!(
            "Invalid CRC for EDINET ZIP member: {}",
            entry.name
        )));
    }
    Ok(bytes)
}

fn attr<'a>(node: Node<'a, '_>, key: &str) -> &'a str {
    node.attribute(key).unwrap_or_default()
}

fn child_text<'a>(node: Node<'a, '_>, key: &str) -> &'a str {
    node.descendants()
        .find(|child| child.has_tag_name((INSTANCE_NS, key)))
        .and_then(|child| child.text())
        .unwrap_or_default()
}

fn xml_source<'a>(node: Node<'_, 'a>) -> &'a str {
    &node.document().input_text()[node.range()]
}

fn qname(node: Node<'_, '_>, value: &str) -> String {
    let value = value.trim();
    let (prefix, local) = value
        .split_once(':')
        .map_or((None, value), |(p, l)| (Some(p), l));
    match node.lookup_namespace_uri(prefix) {
        Some(ns) => format!("{{{ns}}}{local}"),
        None => value.to_owned(),
    }
}

fn dimensions(context: Node<'_, '_>) -> String {
    context
        .descendants()
        .filter(|node| {
            node.has_tag_name((DIMENSIONS_NS, "explicitMember"))
                || node.has_tag_name((DIMENSIONS_NS, "typedMember"))
        })
        .map(|node| {
            let value = if node.has_tag_name((DIMENSIONS_NS, "explicitMember")) {
                qname(node, node.text().unwrap_or_default())
            } else {
                node.children()
                    .find(Node::is_element)
                    .map(xml_source)
                    .unwrap_or_default()
                    .to_owned()
            };
            format!("{} = {value}", qname(node, attr(node, "dimension")))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn unit_measures(unit: Node<'_, '_>) -> String {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for node in unit
        .descendants()
        .filter(|node| node.has_tag_name((INSTANCE_NS, "measure")))
    {
        let parent = node
            .parent_element()
            .map(|p| p.tag_name().name())
            .unwrap_or_default();
        groups
            .entry(parent)
            .or_default()
            .push(qname(node, node.text().unwrap_or_default()));
    }
    let product = |key| groups.get(key).map(|v| v.join(" × ")).unwrap_or_default();
    if groups.contains_key("unitDenominator") {
        format!(
            "({}) / ({})",
            product("unitNumerator"),
            product("unitDenominator")
        )
    } else {
        product("unit")
    }
}

fn row<const N: usize>(values: [&str; N]) -> Vec<TableCellValue> {
    values
        .into_iter()
        .map(|text| TableCellValue {
            // Keep exact financial decimals and IDs, including leading zeroes;
            // long disclosures are explicitly marked for reference to the original.
            text: if text.encode_utf16().count() > 32_767 {
                "[Value exceeds the XLSX cell limit; see the original EDINET instance]".to_owned()
            } else {
                text.to_owned()
            },
            kind: ValueKind::String,
        })
        .collect()
}

fn table<const N: usize>(name: &str, headers: [&str; N], rows: Rows) -> PreviewBlock {
    PreviewBlock::Table {
        title: Some(name.to_owned()),
        depth: 0,
        headers: headers.into_iter().map(str::to_owned).collect(),
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibis_ooxml::zip::{EntryMeta, Writer};

    const LIST: &str = r#"<manifest xmlns="http://disclosure.edinet-fsa.go.jp/2013/manifest">
      <list><instance type="PublicDoc" id="main" preferredFilename="filing.xbrl"/></list>
    </manifest>"#;
    const INSTANCE: &str = r#"<xbrli:xbrl xmlns:xbrli="http://www.xbrl.org/2003/instance"
      xmlns:xbrldi="http://xbrl.org/2006/xbrldi" xmlns:filing="urn:filing">
      <xbrli:context id="period"><xbrli:entity><xbrli:identifier scheme="urn:code">0012</xbrli:identifier>
        <xbrli:segment><xbrldi:explicitMember dimension="filing:Scope">filing:Consolidated</xbrldi:explicitMember></xbrli:segment>
      </xbrli:entity><xbrli:period><xbrli:instant>2026-03-31</xbrli:instant></xbrli:period></xbrli:context>
      <xbrli:unit id="yen"><xbrli:measure xmlns:iso="urn:currency">iso:JPY</xbrli:measure></xbrli:unit>
      <filing:Assets contextRef="period" unitRef="yen" decimals="0">9007199254740993</filing:Assets>
      <filing:Note contextRef="period">=SUM(A1)</filing:Note>
    </xbrli:xbrl>"#;

    pub(super) fn package(members: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = Writer::new();
        for (name, contents) in members {
            zip.add(name, EntryMeta::new(), contents.as_bytes())
                .unwrap();
        }
        zip.finish().unwrap()
    }

    #[test]
    fn imports_manifest_facts_with_exact_values_and_dimensions() {
        let archive = package(&[(MANIFEST, LIST), ("XBRL/PublicDoc/filing.xbrl", INSTANCE)]);
        let opened = open_workbook(&archive).unwrap().unwrap();
        let bytes = opened
            .source
            .save(&opened.presentation, Default::default())
            .unwrap();
        let zip = Archive::new(Arc::from(bytes.as_slice())).unwrap();
        let xml = zip
            .entries()
            .iter()
            .filter(|entry| entry.name.ends_with(".xml"))
            .map(|entry| String::from_utf8(zip.read(entry).unwrap()).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        for expected in [
            "9007199254740993",
            "0012",
            "=SUM(A1)",
            "{urn:filing}Consolidated",
            "{urn:currency}JPY",
        ] {
            assert!(xml.contains(expected), "missing {expected}");
        }
        assert!(!xml.contains("<f>"));
        assert_eq!(crate::open(bytes).unwrap().presentation.slides.len(), 4);
    }

    #[test]
    fn standalone_and_zip_emit_identical_facts_and_metadata() {
        use std::fmt::Write;

        let mut extra = String::new();
        for value in 0..201 {
            writeln!(extra, "<other:Assets xmlns:other=\"urn:other\" contextRef=\"period\" unitRef=\"yen\">{value}</other:Assets>").unwrap();
        }
        let long_text = "開示本文".repeat(100);
        writeln!(
            extra,
            "<filing:Disclosure contextRef=\"period\">{long_text}</filing:Disclosure>"
        )
        .unwrap();
        let instance = INSTANCE
            .replace("9007199254740993", "9007199254<!-- split text -->740993")
            .replace("</xbrli:xbrl>", &format!("{extra}</xbrli:xbrl>"));
        let archive = package(&[(MANIFEST, LIST), ("XBRL/PublicDoc/filing.xbrl", &instance)]);
        let zip = open_workbook(&archive).unwrap().unwrap();
        let standalone = open_instance_workbook("filing.xbrl", instance.as_bytes()).unwrap();
        let reopen = |workbook: Opened| {
            let bytes = workbook
                .source
                .save(&workbook.presentation, Default::default())
                .unwrap();
            crate::open(bytes).unwrap().presentation
        };
        let (zip, standalone) = (reopen(zip), reopen(standalone));
        for sheet in 1..4 {
            let zip_records = crate::structured_preview::sheet_to_json(&zip, sheet).unwrap();
            let standalone_records =
                crate::structured_preview::sheet_to_json(&standalone, sheet).unwrap();
            assert_eq!(zip_records, standalone_records);
        }
        let facts = crate::structured_preview::sheet_to_json(&standalone, 1).unwrap();
        assert_eq!(facts.matches("\"Concept\":").count(), 204);
        assert!(facts.contains("\"9007199254740993\""));
        assert!(facts.contains("urn:other") && facts.contains("urn:filing"));
        assert!(facts.contains(&long_text));
        let contexts = crate::structured_preview::sheet_to_json(&standalone, 2).unwrap();
        assert!(contexts.contains("2026-03-31") && contexts.contains("{urn:filing}Consolidated"));
        let units = crate::structured_preview::sheet_to_json(&standalone, 3).unwrap();
        assert!(units.contains("{urn:currency}JPY"));
        let overview = crate::xbrl::to_markdown(instance.as_bytes()).unwrap();
        assert!(overview.contains("1 件を省略") && overview.contains("この区分では"));
    }

    #[test]
    fn applies_a_label_only_from_the_exact_taxonomy_version() {
        let namespace = "http://disclosure.edinet-fsa.go.jp/taxonomy/jppfs/2025-11-01/jppfs_cor";
        let instance = INSTANCE.replace("urn:filing", namespace);
        let archive = package(&[(MANIFEST, LIST), ("XBRL/PublicDoc/filing.xbrl", &instance)]);
        let schema = format!(
            r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema" targetNamespace="{namespace}">
            <xsd:element id="jppfs_cor_Assets" name="Assets"/>
          </xsd:schema>"#
        );
        let labels = r#"<link:linkbase xmlns:link="http://www.xbrl.org/2003/linkbase" xmlns:xlink="http://www.w3.org/1999/xlink">
          <link:labelLink>
            <link:loc xlink:href="../jppfs_cor_2025-11-01.xsd#jppfs_cor_Assets" xlink:label="key"/>
            <link:label xlink:label="value" xlink:role="http://www.xbrl.org/2003/role/label" xml:lang="ja">資産合計</link:label>
            <link:labelArc xlink:arcrole="http://www.xbrl.org/2003/arcrole/concept-label" xlink:from="key" xlink:to="value"/>
          </link:labelLink>
        </link:linkbase>"#;
        let taxonomy = package(&[
            (
                "Taxonomy/taxonomy/jppfs/2025-11-01/jppfs_cor_2025-11-01.xsd",
                &schema,
            ),
            (
                "Taxonomy/taxonomy/jppfs/2025-11-01/label/jppfs_2025-11-01_lab.xml",
                labels,
            ),
        ]);
        let result = open_workbook_with_taxonomy(&archive, Some(&taxonomy))
            .unwrap()
            .unwrap();
        let facts =
            ibis_doc_model::sheet_calc::sheet_of_slide(&result.presentation.slides[1]).unwrap();
        assert!(facts.cells.iter().any(|cell| cell.text == "資産合計"));
        let old = instance.replace("2025-11-01", "2024-11-01");
        let archive = package(&[(MANIFEST, LIST), ("XBRL/PublicDoc/filing.xbrl", &old)]);
        let result = open_workbook_with_taxonomy(&archive, Some(&taxonomy))
            .unwrap()
            .unwrap();
        let facts =
            ibis_doc_model::sheet_calc::sheet_of_slide(&result.presentation.slides[1]).unwrap();
        assert!(!facts.cells.iter().any(|cell| cell.text == "資産合計"));
    }

    #[test]
    fn shows_visible_inline_chapters_in_manifest_order() {
        let manifest = LIST.replace(
            "preferredFilename=\"filing.xbrl\"/>",
            "preferredFilename=\"filing.xbrl\"><ixbrl>b.htm</ixbrl><ixbrl>a.htm</ixbrl></instance>",
        );
        let first = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:ix="http://www.xbrl.org/2013/inlineXBRL">
             <body><div style="display:none"><ix:header><p>Hidden header</p></ix:header></div>
             <script>Invisible script</script><h1>First chapter</h1><table><tr><td>100</td></tr></table></body>
          </html>"#;
        let second = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Second chapter</h1></body></html>"#;
        let bytes = package(&[
            (MANIFEST, &manifest),
            ("XBRL/PublicDoc/a.htm", second),
            ("XBRL/PublicDoc/b.htm", first),
        ]);
        let doc = open_inline_document(&bytes).unwrap().unwrap();
        let bytes = doc
            .source
            .save(&doc.presentation, Default::default())
            .unwrap();
        let zip = Archive::new(bytes.into()).unwrap();
        let part = zip
            .entries()
            .iter()
            .find(|entry| entry.name == "word/document.xml")
            .unwrap();
        let xml = String::from_utf8(zip.read(part).unwrap()).unwrap();
        assert!(xml.find("First chapter").unwrap() < xml.find("Second chapter").unwrap());
        assert!(xml.contains("<w:tbl>"));
        assert!(!xml.contains("Hidden header") && !xml.contains("Invisible script"));
    }

    #[test]
    fn distinguishes_unrelated_and_incomplete_packages() {
        assert!(
            open_workbook(&package(&[("filing.xbrl", INSTANCE)]))
                .unwrap()
                .is_none()
        );
        let error = open_workbook(&package(&[(MANIFEST, LIST)])).err().unwrap();
        assert!(error.to_string().contains("normalized instance is missing"));
        let invalid = LIST.replace("filing.xbrl", "../filing.xbrl");
        assert!(open_workbook(&package(&[(MANIFEST, &invalid)])).is_err());
    }
}
