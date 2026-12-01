// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Namespace-aware XML extraction engine for [`BindingSpec`].
//!
//! Never evaluates DTDs or scripts, honestly reports XMLDSig presence as
//! [`TrustLevel::DocSignedUnchecked`], and emits typed JSON arrays with
//! per-element [`Provenance`] so extracted XML certificates (e.g. e-Tax
//! TEG800/TEG810) feed directly into downstream form `plan_apply`.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use roxmltree::{Document, Node, ParsingOptions};
use serde_json::{Map, Value, json};

use crate::form_assist::{parse_date_ymd, sha256_hex};

use super::{
    Anchor, BindingNode, BindingSpec, Codec, Diagnostic, DiagnosticKind, DocumentPayload,
    FieldBinding, GroupBinding, Provenance, TrustLevel, XmlRootMatcher, count_display_graphemes,
    json_set_path,
};

const MAX_XML_BYTES: usize = 1024 * 1024;
const XMLDSIG_NS: &str = "http://www.w3.org/2000/09/xmldsig#";

struct XmlExtractCtx<'a> {
    source_id: &'a str,
    source_sha256: String,
    default_ns: String,
    namespaces: &'a BTreeMap<String, String>,
    trust: TrustLevel,
    provenance: BTreeMap<String, Provenance>,
    diagnostics: Vec<Diagnostic>,
}

/// Extracts structured JSON + per-field provenance from a UTF-8 XML document.
pub fn extract_xml(
    bytes: &[u8],
    source_id: &str,
    spec: &BindingSpec,
) -> Result<DocumentPayload, String> {
    if bytes.len() > MAX_XML_BYTES {
        return Err("XML document exceeds 1 MiB limit".into());
    }
    let clean = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(clean).map_err(|_| "XML must be UTF-8".to_string())?;
    let options = ParsingOptions {
        allow_dtd: false,
        ..ParsingOptions::default()
    };
    let doc = Document::parse_with_options(text, options)
        .map_err(|e| format!("Invalid XML: {e}"))?;
    let root = doc.root_element();

    let default_ns = spec
        .matcher
        .xml_root
        .as_ref()
        .map(|r| r.namespace.clone())
        .unwrap_or_else(|| root.tag_name().namespace().unwrap_or_default().to_string());

    if let Some(matcher) = &spec.matcher.xml_root
        && !matches_root(root, matcher, &default_ns, &spec.matcher.xml_namespaces)?
    {
        return Err(format!(
            "XML root <{}> does not match spec '{}'",
            root.tag_name().name(),
            spec.id
        ));
    }

    let has_xmldsig = root.descendants().any(|n| {
        n.is_element()
            && n.tag_name().name() == "Signature"
            && n.tag_name().namespace() == Some(XMLDSIG_NS)
    });

    let mut ctx = XmlExtractCtx {
        source_id,
        source_sha256: sha256_hex(bytes),
        default_ns,
        namespaces: &spec.matcher.xml_namespaces,
        trust: if has_xmldsig {
            TrustLevel::DocSignedUnchecked
        } else {
            TrustLevel::Extracted
        },
        provenance: BTreeMap::new(),
        diagnostics: Vec::new(),
    };

    let mut data = Value::Object(Map::new());
    for node in &spec.nodes {
        extract_node(&mut ctx, root, "", "", node, &mut data);
    }

    Ok(DocumentPayload {
        spec_id: spec.id.clone(),
        data,
        provenance: ctx.provenance,
        diagnostics: ctx.diagnostics,
    })
}

fn matches_root(
    root: Node<'_, '_>,
    matcher: &XmlRootMatcher,
    default_ns: &str,
    namespaces: &BTreeMap<String, String>,
) -> Result<bool, String> {
    let tag = root.tag_name();
    if tag.name() != matcher.name || tag.namespace().unwrap_or_default() != matcher.namespace {
        return Ok(false);
    }
    if !matcher
        .attributes
        .iter()
        .all(|(k, v)| root.attribute(k.as_str()) == Some(v.as_str()))
    {
        return Ok(false);
    }
    for sel in &matcher.elements {
        let nodes = select_path(root, &sel.path, default_ns, namespaces)?;
        let [single] = nodes.as_slice() else {
            return Ok(false);
        };
        if leaf_text(*single).is_none_or(|t| t.trim() != sel.value) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn resolve_segment<'a>(
    segment: &'a str,
    default_ns: &'a str,
    namespaces: &'a BTreeMap<String, String>,
) -> Result<(&'a str, &'a str), String> {
    if let Some((prefix, local)) = segment.split_once(':') {
        let ns = namespaces
            .get(prefix)
            .map(String::as_str)
            .ok_or_else(|| format!("Unknown XML namespace prefix '{prefix}'"))?;
        Ok((ns, local))
    } else {
        Ok((default_ns, segment))
    }
}

fn select_path<'a, 'input>(
    scope: Node<'a, 'input>,
    path: &[String],
    default_ns: &str,
    namespaces: &BTreeMap<String, String>,
) -> Result<Vec<Node<'a, 'input>>, String> {
    if path.is_empty() {
        return Ok(vec![scope]);
    }
    let mut current = vec![scope];
    for seg in path {
        let (expected_ns, expected_local) = resolve_segment(seg, default_ns, namespaces)?;
        let mut next = Vec::new();
        for node in current {
            for child in node.children().filter(Node::is_element) {
                let tag = child.tag_name();
                if tag.name() == expected_local
                    && tag.namespace().unwrap_or_default() == expected_ns
                {
                    next.push(child);
                }
            }
        }
        current = next;
    }
    Ok(current)
}

fn leaf_text(node: Node<'_, '_>) -> Option<String> {
    if node.children().any(|n| n.is_element()) {
        return None;
    }
    let mut out = String::new();
    for child in node.children() {
        if let Some(t) = child.text() {
            out.push_str(t);
        }
    }
    Some(out)
}

fn join_path(prefix: &str, path: &str) -> String {
    if prefix.is_empty() {
        path.to_string()
    } else if path.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}.{path}")
    }
}

fn join_xml_anchor(base: &str, rel: &str) -> String {
    if base.is_empty() {
        format!("/{rel}")
    } else if rel.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{rel}")
    }
}

fn extract_node(
    ctx: &mut XmlExtractCtx<'_>,
    scope: Node<'_, '_>,
    json_prefix: &str,
    xml_prefix: &str,
    node: &BindingNode,
    target_obj: &mut Value,
) {
    match node {
        BindingNode::Field(f) => {
            if let Some((val, anchor_str)) =
                extract_field(ctx, scope, json_prefix, xml_prefix, f)
            {
                json_set_path(target_obj, &f.path, val);
                let prov_key = join_path(json_prefix, &f.path);
                ctx.provenance.insert(
                    prov_key,
                    Provenance {
                        source_id: ctx.source_id.to_string(),
                        source_sha256: ctx.source_sha256.clone(),
                        anchor: anchor_str,
                        trust: ctx.trust,
                    },
                );
            }
        }
        BindingNode::Group(g) => {
            extract_group(ctx, scope, json_prefix, xml_prefix, g, target_obj);
        }
        BindingNode::SlotTable(_) | BindingNode::OneOf(_) => {}
    }
}

fn extract_group(
    ctx: &mut XmlExtractCtx<'_>,
    scope: Node<'_, '_>,
    json_prefix: &str,
    xml_prefix: &str,
    g: &GroupBinding,
    target_obj: &mut Value,
) {
    let Anchor::XmlPath(ref container_path) = g.container else {
        return;
    };
    let Ok(matches) = select_path(scope, container_path, &ctx.default_ns, ctx.namespaces) else {
        ctx.diagnostics.push(Diagnostic {
            path: join_path(json_prefix, &g.path),
            label: g.label.clone(),
            kind: DiagnosticKind::InvalidValue,
            message: format!("XML グループパス '{}' を解決できません", container_path.join("/")),
        });
        return;
    };

    let group_json_base = join_path(json_prefix, &g.path);
    let container_rel = container_path.join("/");
    let mut items = Vec::with_capacity(matches.len());

    for (idx, elem) in matches.into_iter().enumerate() {
        let mut item_obj = Value::Object(Map::new());
        let item_json_prefix = format!("{group_json_base}.{idx}");
        let item_xml_prefix = format!("{}[{}]", join_xml_anchor(xml_prefix, &container_rel), idx + 1);
        for child in &g.children {
            extract_node(
                ctx,
                elem,
                &item_json_prefix,
                &item_xml_prefix,
                child,
                &mut item_obj,
            );
        }
        items.push(item_obj);
    }

    json_set_path(target_obj, &g.path, Value::Array(items));
}

fn read_single_xml_text(
    ctx: &XmlExtractCtx<'_>,
    scope: Node<'_, '_>,
    anchor: &Anchor,
) -> Result<Option<String>, String> {
    let Anchor::XmlPath(path) = anchor else {
        return Err("Expected XmlPath anchor".into());
    };
    let nodes = select_path(scope, path, &ctx.default_ns, ctx.namespaces)?;
    match nodes.as_slice() {
        [] => Ok(None),
        [single] => Ok(leaf_text(*single).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())),
        _ => Err(format!("Multiple XML elements matched '{}'", path.join("/"))),
    }
}

fn extract_field(
    ctx: &mut XmlExtractCtx<'_>,
    scope: Node<'_, '_>,
    json_prefix: &str,
    xml_prefix: &str,
    f: &FieldBinding,
) -> Option<(Value, String)> {
    let full_path = join_path(json_prefix, &f.path);

    match &f.codec {
        Codec::Constant { value } => Some((Value::String(value.clone()), "constant".into())),
        Codec::SplitDateYmd => {
            if f.anchors.len() != 3 {
                return None;
            }
            let y = read_single_xml_text(ctx, scope, &f.anchors[0]);
            let m = read_single_xml_text(ctx, scope, &f.anchors[1]);
            let d = read_single_xml_text(ctx, scope, &f.anchors[2]);
            let anchor_summary = join_xml_anchor(
                xml_prefix,
                &f.anchors
                    .iter()
                    .map(Anchor::summary)
                    .collect::<Vec<_>>()
                    .join("+"),
            );
            match (y, m, d) {
                (Ok(None), Ok(None), Ok(None)) => {
                    if f.constraints.required {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::MissingRequired,
                            message: format!("必須日付項目「{}」が XML にありません", f.label),
                        });
                    }
                    None
                }
                (Ok(Some(ys)), Ok(Some(ms)), Ok(Some(ds))) => {
                    if let (Ok(yi), Ok(mu), Ok(du)) = (ys.parse::<i32>(), ms.parse::<u32>(), ds.parse::<u32>())
                        && let Some(date) = NaiveDate::from_ymd_opt(yi, mu, du)
                    {
                        Some((Value::String(date.format("%Y-%m-%d").to_string()), anchor_summary))
                    } else {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::InvalidValue,
                            message: format!("「{}」の日付が不正です: {ys}-{ms}-{ds}", f.label),
                        });
                        None
                    }
                }
                _ => {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::InvalidValue,
                        message: format!("「{}」の年月日要素が不完全です", f.label),
                    });
                    None
                }
            }
        }
        _ => {
            let anchor = f.anchors.first()?;
            let anchor_str = join_xml_anchor(xml_prefix, &anchor.summary());
            let raw = match read_single_xml_text(ctx, scope, anchor) {
                Ok(Some(v)) => v,
                Ok(None) => {
                    if f.constraints.required {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::MissingRequired,
                            message: format!("必須項目「{}」({})が XML にありません", f.label, anchor_str),
                        });
                    }
                    return None;
                }
                Err(e) => {
                    ctx.diagnostics.push(Diagnostic {
                        path: full_path,
                        label: f.label.clone(),
                        kind: DiagnosticKind::InvalidValue,
                        message: format!("「{}」: {e}", f.label),
                    });
                    return None;
                }
            };

            match &f.codec {
                Codec::Text { .. } => {
                    if let Some(max) = f.constraints.max_chars {
                        let chars = count_display_graphemes(&raw);
                        if chars > max {
                            ctx.diagnostics.push(Diagnostic {
                                path: full_path,
                                label: f.label.clone(),
                                kind: DiagnosticKind::TooLong { chars, max },
                                message: format!("「{}」が字数上限({max})を超えています({chars}文字)", f.label),
                            });
                            return None;
                        }
                    }
                    Some((Value::String(raw), anchor_str))
                }
                Codec::Integer => match raw.parse::<i64>() {
                    Ok(n) => {
                        if f.constraints.min_int.is_some_and(|min| n < min)
                            || f.constraints.max_int.is_some_and(|max| n > max)
                        {
                            ctx.diagnostics.push(Diagnostic {
                                path: full_path,
                                label: f.label.clone(),
                                kind: DiagnosticKind::InvalidValue,
                                message: format!("「{}」の値 {n} が範囲外です", f.label),
                            });
                            return None;
                        }
                        Some((json!(n), anchor_str))
                    }
                    Err(_) => {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::InvalidValue,
                            message: format!("「{}」を整数として解釈できません: '{raw}'", f.label),
                        });
                        None
                    }
                },
                Codec::Bool => match raw.to_ascii_lowercase().as_str() {
                    "true" | "1" => Some((Value::Bool(true), anchor_str)),
                    "false" | "0" => Some((Value::Bool(false), anchor_str)),
                    _ => {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::InvalidValue,
                            message: format!("「{}」を真偽値として解釈できません: '{raw}'", f.label),
                        });
                        None
                    }
                },
                Codec::DateIso | Codec::DateJa => {
                    if let Some(d) = parse_date_ymd(&raw) {
                        Some((
                            Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
                            anchor_str,
                        ))
                    } else {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::InvalidValue,
                            message: format!("「{}」の日付が不正です: '{raw}'", f.label),
                        });
                        None
                    }
                }
                Codec::CodeMap { map, fallback_raw } => {
                    if let Some(mapped) = map.get(&raw) {
                        Some((Value::String(mapped.clone()), anchor_str))
                    } else if *fallback_raw {
                        Some((Value::String(raw), anchor_str))
                    } else {
                        ctx.diagnostics.push(Diagnostic {
                            path: full_path,
                            label: f.label.clone(),
                            kind: DiagnosticKind::UnsupportedOption,
                            message: format!("「{}」のコード '{raw}' は未対応です", f.label),
                        });
                        None
                    }
                }
                _ => None,
            }
        }
    }
}
