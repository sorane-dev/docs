// SPDX-License-Identifier: AGPL-3.0-only
//! Pure-Rust static inspector and migration helper for JustSystems xfy XVCD
//! (XML Vocabulary Description, `.xvcd`) definitions.
//!
//! Extracts vocabulary/root metadata, template rules, XPath field bindings,
//! commands, and UI definitions into Markdown, multi-sheet XLSX inventory
//! workbooks, and `BindingSpec` drafts without executing scripts.

use std::collections::BTreeMap;
use std::fmt::Write;

use roxmltree::Node;

use crate::format_util::{
    DEFAULT_MAX_XML_BYTES, DEFAULT_MAX_XML_NODES, collect_xml_text, decode_xml_bytes,
    escape_md_cell, looks_like_xml, parse_xml_bounded, strip_external_doctype, xml_sniff_head,
};
use crate::{Error, Opened};

const XVCD_NS: &str = "http://xmlns.xfy.com/xvcd";
const MAX_ITEMS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XvcdBinding {
    pub template_match: String,
    pub widget: String,
    pub xpath: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XvcdTemplate {
    pub match_expr: String,
    pub mode: Option<String>,
    pub binding_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XvcdCommand {
    pub name: String,
    pub label: String,
    pub action_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XvcdUiItem {
    pub kind: String,
    pub name: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XvcdSummary {
    pub version: String,
    pub vocabulary_name: String,
    pub target_namespace: String,
    pub root_element: String,
    pub templates: Vec<XvcdTemplate>,
    pub bindings: Vec<XvcdBinding>,
    pub commands: Vec<XvcdCommand>,
    pub ui_items: Vec<XvcdUiItem>,
}

/// Returns `true` if `data` is a JustSystems xfy XVCD XML document.
pub fn is_xvcd(data: &[u8]) -> bool {
    if data.is_empty() || data.len() > DEFAULT_MAX_XML_BYTES || !looks_like_xml(data) {
        return false;
    }
    let head = xml_sniff_head(data, 4096);
    head.contains(XVCD_NS)
        || ((head.contains("<xvcd:xvcd") || head.contains("<xvcd "))
            && (head.contains("vocabulary") || head.contains("template")))
}

fn is_xvcd_elem(node: Node<'_, '_>, local: &str) -> bool {
    node.is_element()
        && node.tag_name().name() == local
        && node
            .tag_name()
            .namespace()
            .is_none_or(|ns| ns == XVCD_NS || ns.is_empty())
}

pub fn inspect_xvcd(data: &[u8]) -> Result<XvcdSummary, Error> {
    let text = decode_xml_bytes(data);
    let clean = strip_external_doctype(&text);
    let doc = parse_xml_bounded(
        &clean,
        "XVCD XML",
        DEFAULT_MAX_XML_BYTES,
        DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    if root.tag_name().name() != "xvcd"
        && root.tag_name().namespace() != Some(XVCD_NS)
    {
        return Err(Error::new("Not a valid XVCD XML document"));
    }

    let version = root.attribute("version").unwrap_or("-").to_string();
    let vocab = root
        .descendants()
        .find(|n| is_xvcd_elem(*n, "vocabulary"));
    let vocabulary_name = vocab
        .and_then(|v| v.attribute("name"))
        .or_else(|| root.attribute("name"))
        .unwrap_or("XVCD ボキャブラリ")
        .to_string();
    let target_namespace = vocab
        .and_then(|v| v.attribute("namespace").or_else(|| v.attribute("targetNamespace")))
        .or_else(|| {
            root.namespaces()
                .find(|ns| ns.uri() != XVCD_NS && ns.name().is_some())
                .map(|ns| ns.uri())
        })
        .unwrap_or("-")
        .to_string();
    let root_element = root
        .descendants()
        .find(|n| is_xvcd_elem(*n, "root"))
        .and_then(|r| r.attribute("name").or_else(|| r.attribute("match")))
        .or_else(|| vocab.and_then(|v| v.attribute("root")))
        .unwrap_or("-")
        .to_string();

    let mut templates = Vec::new();
    let mut bindings = Vec::new();
    for tpl in root
        .descendants()
        .filter(|n| is_xvcd_elem(*n, "template"))
        .take(MAX_ITEMS)
    {
        let match_expr = tpl.attribute("match").unwrap_or("*").to_string();
        let mode = tpl.attribute("mode").map(str::to_string);
        let mut tpl_bindings = 0usize;
        for el in tpl.descendants().filter(|n| n.is_element()) {
            let local = el.tag_name().name();
            if matches!(
                local,
                "input" | "text" | "value-of" | "textarea" | "select" | "checkbox" | "table"
            ) && let Some(xpath) = el
                .attribute("select")
                .or_else(|| el.attribute("ref"))
                .or_else(|| el.attribute("bind"))
            {
                let label = el
                    .attribute("label")
                    .map(str::to_string)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        let t = collect_xml_text(el);
                        if t.is_empty() {
                            xpath.to_string()
                        } else {
                            t
                        }
                    });
                if bindings.len() < MAX_ITEMS {
                    bindings.push(XvcdBinding {
                        template_match: match_expr.clone(),
                        widget: local.to_string(),
                        xpath: xpath.to_string(),
                        label,
                    });
                }
                tpl_bindings += 1;
            }
        }
        templates.push(XvcdTemplate {
            match_expr,
            mode,
            binding_count: tpl_bindings,
        });
    }

    let mut commands = Vec::new();
    for cmd in root
        .descendants()
        .filter(|n| is_xvcd_elem(*n, "command"))
        .take(MAX_ITEMS)
    {
        let name = cmd.attribute("name").unwrap_or("-").to_string();
        let label = cmd
            .attribute("label")
            .or_else(|| cmd.attribute("description"))
            .unwrap_or(&name)
            .to_string();
        let action_count = cmd
            .descendants()
            .filter(|n| is_xvcd_elem(*n, "action") || is_xvcd_elem(*n, "script"))
            .count();
        commands.push(XvcdCommand {
            name,
            label,
            action_count,
        });
    }

    let mut ui_items = Vec::new();
    for ui in root.descendants().filter(|n| {
        n.is_element() && matches!(n.tag_name().name(), "menu" | "menuitem" | "toolbar" | "button")
    }) {
        if ui_items.len() >= MAX_ITEMS {
            break;
        }
        let kind = ui.tag_name().name().to_string();
        let name = ui
            .attribute("label")
            .or_else(|| ui.attribute("name"))
            .unwrap_or("-")
            .to_string();
        let command = ui
            .attribute("command")
            .or_else(|| ui.attribute("onAction"))
            .unwrap_or("-")
            .to_string();
        ui_items.push(XvcdUiItem {
            kind,
            name,
            command,
        });
    }

    Ok(XvcdSummary {
        version,
        vocabulary_name,
        target_namespace,
        root_element,
        templates,
        bindings,
        commands,
        ui_items,
    })
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_xvcd(data)?;
    let mut md = format!("# JustSystems xfy XVCD 定義 ({})\n\n", escape_md_cell(&s.vocabulary_name));
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| XVCD バージョン | `{}` |", escape_md_cell(&s.version));
    let _ = writeln!(md, "| 対象名前空間 | `{}` |", escape_md_cell(&s.target_namespace));
    let _ = writeln!(md, "| ルート要素 | `{}` |", escape_md_cell(&s.root_element));
    let _ = writeln!(md, "| テンプレート数 | {} |", s.templates.len());
    let _ = writeln!(md, "| 抽出バインディング数 | {} |", s.bindings.len());
    let _ = writeln!(md, "| コマンド / UI 定義数 | {} / {} |", s.commands.len(), s.ui_items.len());

    if !s.bindings.is_empty() {
        md.push_str("\n## XPath バインディング一覧\n\n| テンプレート | ウィジェット | XPath | ラベル |\n| --- | --- | --- | --- |\n");
        for b in s.bindings.iter().take(200) {
            let _ = writeln!(
                md,
                "| `{}` | `{}` | `{}` | {} |",
                escape_md_cell(&b.template_match),
                escape_md_cell(&b.widget),
                escape_md_cell(&b.xpath),
                escape_md_cell(&b.label),
            );
        }
    }

    if !s.commands.is_empty() {
        md.push_str("\n## コマンド資産棚卸し\n\n| コマンド名 | ラベル | アクション数 |\n| --- | --- | ---: |\n");
        for c in s.commands.iter().take(100) {
            let _ = writeln!(
                md,
                "| `{}` | {} | {} |",
                escape_md_cell(&c.name),
                escape_md_cell(&c.label),
                c.action_count,
            );
        }
    }

    Ok(md)
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

fn text_cell(s: &str) -> ibis_doc_model::CellValue {
    ibis_doc_model::CellValue::Text(s.to_string().into())
}

/// Export an XVCD definition as a multi-sheet XLSX inventory workbook.
pub fn open_workbook(data: &[u8]) -> Result<Opened, Error> {
    let s = inspect_xvcd(data)?;
    crate::workbook_assembly::assemble(|tpl| {
        let info_rows = vec![
            vec![text_cell("項目"), text_cell("値")],
            vec![text_cell("ボキャブラリ名"), text_cell(&s.vocabulary_name)],
            vec![text_cell("XVCD バージョン"), text_cell(&s.version)],
            vec![text_cell("対象名前空間"), text_cell(&s.target_namespace)],
            vec![text_cell("ルート要素"), text_cell(&s.root_element)],
            vec![
                text_cell("テンプレート数"),
                ibis_doc_model::CellValue::Number(s.templates.len() as f64),
            ],
            vec![
                text_cell("バインディング数"),
                ibis_doc_model::CellValue::Number(s.bindings.len() as f64),
            ],
        ];
        let mut tpl_rows = vec![vec![
            text_cell("match"),
            text_cell("mode"),
            text_cell("バインディング数"),
        ]];
        for t in &s.templates {
            tpl_rows.push(vec![
                text_cell(&t.match_expr),
                text_cell(t.mode.as_deref().unwrap_or("-")),
                ibis_doc_model::CellValue::Number(t.binding_count as f64),
            ]);
        }
        let mut bind_rows = vec![vec![
            text_cell("テンプレート"),
            text_cell("ウィジェット"),
            text_cell("XPath"),
            text_cell("ラベル"),
        ]];
        for b in &s.bindings {
            bind_rows.push(vec![
                text_cell(&b.template_match),
                text_cell(&b.widget),
                text_cell(&b.xpath),
                text_cell(&b.label),
            ]);
        }
        let mut cmd_rows = vec![vec![
            text_cell("種別"),
            text_cell("名前"),
            text_cell("ラベル / コマンド"),
            text_cell("アクション数"),
        ]];
        for c in &s.commands {
            cmd_rows.push(vec![
                text_cell("command"),
                text_cell(&c.name),
                text_cell(&c.label),
                ibis_doc_model::CellValue::Number(c.action_count as f64),
            ]);
        }
        for u in &s.ui_items {
            cmd_rows.push(vec![
                text_cell(&u.kind),
                text_cell(&u.name),
                text_cell(&u.command),
                ibis_doc_model::CellValue::Number(0.0),
            ]);
        }

        Ok(vec![
            (
                "概要".to_string(),
                crate::workbook_assembly::table_sheet(tpl, info_rows)?,
            ),
            (
                "テンプレート".to_string(),
                crate::workbook_assembly::table_sheet(tpl, tpl_rows)?,
            ),
            (
                "バインディング".to_string(),
                crate::workbook_assembly::table_sheet(tpl, bind_rows)?,
            ),
            (
                "コマンド・UI".to_string(),
                crate::workbook_assembly::table_sheet(tpl, cmd_rows)?,
            ),
        ])
    })
}

impl XvcdSummary {
    /// Convert extracted XVCD XPath bindings into a draft `BindingSpec`.
    pub fn to_binding_spec(&self) -> crate::binding_ir::BindingSpec {
        use crate::binding_ir::{
            Anchor, BindingNode, BindingSpec, BoundaryRules, Capability, Codec, Constraints,
            DocumentFormat, DocumentMatcher, FieldBinding, XmlRootMatcher,
        };
        let mut used_paths = BTreeMap::<String, usize>::new();
        let normalize_segs = |a: &str, b: &str| -> Vec<String> {
            let mut segs: Vec<String> = a
                .split('/')
                .chain(b.split('/'))
                .map(|s| {
                    let s = s.trim().trim_start_matches('@');
                    s.split('[').next().unwrap_or(s).trim()
                })
                .filter(|s| !s.is_empty() && *s != "*" && *s != "." && *s != "text()")
                .map(str::to_string)
                .collect();
            if segs.is_empty() {
                segs.push("value".to_string());
            }
            segs
        };

        let nodes = self
            .bindings
            .iter()
            .map(|b| {
                let segs = normalize_segs(&b.template_match, &b.xpath);
                let base_path = segs.join(".");
                let count = used_paths.entry(base_path.clone()).or_insert(0);
                *count += 1;
                let path = if *count > 1 {
                    format!("{base_path}_{}", *count)
                } else {
                    base_path
                };
                BindingNode::Field(FieldBinding {
                    path,
                    label: b.label.clone(),
                    anchors: vec![Anchor::XmlPath(segs)],
                    codec: Codec::Text {
                        preserve_leading_zeros: false,
                    },
                    owner: None,
                    constraints: Constraints::default(),
                    unsupported_anchors: Vec::new(),
                })
            })
            .collect();

        let xml_root = if self.root_element != "-" {
            Some(XmlRootMatcher {
                namespace: if self.target_namespace == "-" {
                    String::new()
                } else {
                    self.target_namespace.clone()
                },
                name: self.root_element.clone(),
                attributes: BTreeMap::new(),
                elements: Vec::new(),
            })
        } else {
            None
        };

        BindingSpec {
            id: format!("xvcd:{}", self.vocabulary_name),
            version: if self.version == "-" {
                "1.0.0".to_string()
            } else {
                self.version.clone()
            },
            title: self.vocabulary_name.clone(),
            format: DocumentFormat::Xml,
            capability: Capability::ReadWrite,
            matcher: DocumentMatcher {
                xml_root,
                ..Default::default()
            },
            boundaries: BoundaryRules::default(),
            nodes,
        }
    }
}

pub fn inspect_to_binding_spec(data: &[u8]) -> Result<crate::binding_ir::BindingSpec, Error> {
    Ok(inspect_xvcd(data)?.to_binding_spec())
}

/// Render a static form wireframe SVG from an XVCD vocabulary definition.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let s = inspect_xvcd(data)?;
    let rows = s.bindings.len().clamp(1, 24);
    let height = 96 + rows * 34;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 640 {height}\" width=\"640\" height=\"{height}\">\n"
    );
    svg.push_str("<rect width=\"640\" height=\"100%\" fill=\"#f8fafc\"/>\n");
    svg.push_str("<rect x=\"16\" y=\"16\" width=\"608\" height=\"52\" rx=\"8\" fill=\"#1e293b\"/>\n");
    let _ = writeln!(
        svg,
        "<text x=\"32\" y=\"48\" font-family=\"sans-serif\" font-size=\"16\" font-weight=\"bold\" fill=\"#ffffff\">[xfy XVCD] {}</text>",
        crate::format_util::escape_xml(&s.vocabulary_name)
    );
    for (idx, b) in s.bindings.iter().take(24).enumerate() {
        let y = 84 + idx * 34;
        let _ = writeln!(
            svg,
            "<rect x=\"24\" y=\"{y}\" width=\"592\" height=\"28\" rx=\"4\" fill=\"#ffffff\" stroke=\"#cbd5e1\"/>"
        );
        let _ = writeln!(
            svg,
            "<text x=\"34\" y=\"{}\" font-family=\"sans-serif\" font-size=\"12\" fill=\"#0f172a\">{}</text>",
            y + 18,
            crate::format_util::escape_xml(&b.label)
        );
        let _ = writeln!(
            svg,
            "<text x=\"320\" y=\"{}\" font-family=\"monospace\" font-size=\"11\" fill=\"#475569\">[{}] {}</text>",
            y + 18,
            crate::format_util::escape_xml(&b.widget),
            crate::format_util::escape_xml(&b.xpath)
        );
    }
    svg.push_str("</svg>");
    Ok(svg)
}

/// Export a draft `*.view.json` XML display definition from an XVCD file.
pub fn to_view_json(data: &[u8]) -> Result<String, Error> {
    let s = inspect_xvcd(data)?;
    let fields: Vec<serde_json::Value> = s
        .bindings
        .iter()
        .map(|b| {
            serde_json::json!({
                "label": b.label,
                "xpath": format!("{}/{}", b.template_match, b.xpath),
                "widget": b.widget,
            })
        })
        .collect();
    let doc = serde_json::json!({
        "title": s.vocabulary_name,
        "version": s.version,
        "namespace": s.target_namespace,
        "root": s.root_element,
        "fields": fields,
    });
    serde_json::to_string_pretty(&doc).map_err(|e| Error::new(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xvcd_to_markdown_xlsx_and_binding_spec() {
        let xvcd = r#"<?xml version="1.0" encoding="UTF-8"?>
<xvcd:xvcd xmlns:xvcd="http://xmlns.xfy.com/xvcd" xmlns:inv="http://example.com/invoice" version="1.0">
  <xvcd:vocabulary name="請求書ボキャブラリ" namespace="http://example.com/invoice" root="invoice">
    <xvcd:root name="invoice"/>
  </xvcd:vocabulary>
  <xvcd:template match="inv:invoice">
    <xvcd:input select="inv:number[1]" label="請求書番号"/>
    <xvcd:input select="inv:total" label="合計金額"/>
  </xvcd:template>
  <xvcd:command name="recalc" label="再計算">
    <xvcd:action/>
  </xvcd:command>
  <xvcd:ui>
    <xvcd:menu label="帳票">
      <xvcd:menuitem label="再計算実行" command="recalc"/>
    </xvcd:menu>
  </xvcd:ui>
</xvcd:xvcd>"#
            .as_bytes();

        assert!(is_xvcd(xvcd));
        let summary = inspect_xvcd(xvcd).unwrap();
        assert_eq!(summary.vocabulary_name, "請求書ボキャブラリ");
        assert_eq!(summary.bindings.len(), 2);
        assert_eq!(summary.commands.len(), 1);
        assert_eq!(summary.ui_items.len(), 2);

        let md = to_markdown(xvcd).unwrap();
        assert!(md.contains("請求書ボキャブラリ"));
        assert!(md.contains("inv:number[1]"));
        assert!(md.contains("再計算"));

        let svg = to_svg(xvcd).unwrap();
        assert!(svg.contains("[xfy XVCD] 請求書ボキャブラリ"));
        assert!(svg.contains("請求書番号"));

        let vj = to_view_json(xvcd).unwrap();
        assert!(vj.contains("請求書ボキャブラリ"));
        assert!(vj.contains("inv:number[1]"));

        let wb = open_workbook(xvcd).unwrap();
        let names: Vec<_> = wb
            .presentation
            .slides
            .iter()
            .filter_map(|s| s.name.as_deref())
            .collect();
        assert_eq!(names, vec!["概要", "テンプレート", "バインディング", "コマンド・UI"]);

        let spec = inspect_to_binding_spec(xvcd).unwrap();
        assert_eq!(spec.nodes.len(), 2);
        assert_eq!(
            spec.matcher.xml_root.as_ref().map(|r| r.name.as_str()),
            Some("invoice")
        );
        if let crate::binding_ir::BindingNode::Field(f) = &spec.nodes[0] {
            assert_eq!(f.path, "inv:invoice.inv:number");
        } else {
            panic!("expected Field");
        }
    }
}
