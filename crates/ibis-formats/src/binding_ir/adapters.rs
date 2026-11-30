// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Adapters compiling existing repo mapping/view/form definitions into the unified [`BindingSpec`].

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::form_assist::{FormMapping, FormTarget, FormValueType};

use super::{
    Anchor, BindingNode, BindingSpec, BoundaryRules, Capability, CellAnchorMatch, Codec,
    Constraints, DocumentFormat, DocumentMatcher, ExcludedRegion, FieldBinding, GroupBinding,
    OneOfBinding, OneOfBranch, XmlElementSelector, XmlRootMatcher,
};

// ---------------------------------------------------------------------------
// 1. Employment Certificate `mapping.json` Adapter
// ---------------------------------------------------------------------------

/// Compiles `scripts/employment-schema/mapping.json` into a bidirectional [`BindingSpec`].
pub fn from_employment_mapping_json(bytes: &[u8]) -> Result<BindingSpec, String> {
    let root: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid mapping JSON: {e}"))?;
    let obj = root
        .as_object()
        .ok_or_else(|| "Employment mapping must be a JSON object".to_string())?;

    let version = obj
        .get("version")
        .and_then(|v| v.as_u64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_string)))
        .unwrap_or_else(|| "1".to_string());
    let title = obj
        .get("template")
        .and_then(Value::as_str)
        .unwrap_or("就労証明書マッピング")
        .to_string();
    let sheet = obj.get("sheet").and_then(Value::as_str).map(str::to_string);

    let mut excluded = Vec::new();
    if let Some(excl_obj) = obj.get("excluded").and_then(Value::as_object) {
        for (range, reason) in excl_obj {
            excluded.push(ExcludedRegion {
                anchor: if range.contains(':') {
                    Anchor::XlsxRange(range.clone())
                } else {
                    Anchor::XlsxCell(range.clone())
                },
                reason: reason.as_str().unwrap_or_default().to_string(),
            });
        }
    }

    let mut nodes = Vec::new();
    if let Some(common) = obj.get("common").and_then(Value::as_object) {
        collect_employment_rules("", common, &mut nodes)?;
    }

    if let Some(schedules) = obj.get("schedules").and_then(Value::as_object) {
        let mut branches = Vec::new();
        for (kind, branch_val) in schedules {
            let branch_obj = branch_val
                .as_object()
                .ok_or_else(|| format!("Schedule branch '{kind}' must be an object"))?;
            let mut branch_nodes = Vec::new();
            collect_employment_rules("", branch_obj, &mut branch_nodes)?;
            branches.push(OneOfBranch {
                name: kind.clone(),
                nodes: branch_nodes,
            });
        }
        nodes.push(BindingNode::OneOf(OneOfBinding {
            path: "work_schedule".into(),
            label: "就労時間・日数区分".into(),
            discriminator: "kind".into(),
            branches,
        }));
    }

    Ok(BindingSpec {
        id: "employment-certificate".into(),
        version,
        title,
        format: DocumentFormat::Xlsx,
        capability: Capability::ReadWrite,
        matcher: DocumentMatcher {
            sheet,
            ..DocumentMatcher::default()
        },
        boundaries: BoundaryRules { excluded },
        nodes,
    })
}

fn collect_employment_rules(
    prefix: &str,
    map: &Map<String, Value>,
    out: &mut Vec<BindingNode>,
) -> Result<(), String> {
    for (key, val) in map {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        let rule = val
            .as_object()
            .ok_or_else(|| format!("Rule at '{path}' must be an object"))?;

        if let Some(cell) = rule.get("text").and_then(Value::as_str) {
            out.push(BindingNode::Field(FieldBinding {
                path: path.clone(),
                label: key.clone(),
                anchors: vec![Anchor::XlsxCell(cell.to_string())],
                codec: Codec::Text {
                    preserve_leading_zeros: true,
                },
                owner: Some("employer".into()),
                constraints: Constraints {
                    required: true,
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            }));
        } else if let Some(date_arr) = rule.get("date").and_then(Value::as_array) {
            let anchors: Vec<Anchor> = date_arr
                .iter()
                .filter_map(|v| v.as_str().map(|s| Anchor::XlsxCell(s.to_string())))
                .collect();
            if anchors.len() != 3 {
                return Err(format!("Date rule at '{path}' requires 3 cell addresses"));
            }
            out.push(BindingNode::Field(FieldBinding {
                path: path.clone(),
                label: key.clone(),
                anchors,
                codec: Codec::SplitDateYmd,
                owner: Some("employer".into()),
                constraints: Constraints {
                    required: true,
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            }));
        } else if let Some(choice_obj) = rule.get("choice").and_then(Value::as_object) {
            let mut options = BTreeMap::new();
            for (opt, cell_val) in choice_obj {
                let cell = cell_val
                    .as_str()
                    .ok_or_else(|| format!("Choice option '{opt}' at '{path}' must be a cell"))?;
                options.insert(opt.clone(), Anchor::XlsxCell(cell.to_string()));
            }
            let unsupported_anchors: Vec<Anchor> = rule
                .get("unsupported")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| Anchor::XlsxCell(s.to_string())))
                        .collect()
                })
                .unwrap_or_default();
            out.push(BindingNode::Field(FieldBinding {
                path: path.clone(),
                label: key.clone(),
                anchors: Vec::new(),
                codec: Codec::RadioMark {
                    checked: "☑".into(),
                    unchecked: "□".into(),
                    options,
                },
                owner: Some("employer".into()),
                constraints: Constraints {
                    required: true,
                    ..Constraints::default()
                },
                unsupported_anchors,
            }));
        } else if let Some(cell) = rule.get("integer").and_then(Value::as_str) {
            let max_int = rule.get("maximum").and_then(Value::as_i64);
            out.push(BindingNode::Field(FieldBinding {
                path: path.clone(),
                label: key.clone(),
                anchors: vec![Anchor::XlsxCell(cell.to_string())],
                codec: Codec::Integer,
                owner: Some("employer".into()),
                constraints: Constraints {
                    required: true,
                    min_int: Some(0),
                    max_int,
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            }));
        } else if let Some(constant) = rule.get("constant").and_then(Value::as_str) {
            out.push(BindingNode::Field(FieldBinding {
                path: path.clone(),
                label: key.clone(),
                anchors: Vec::new(),
                codec: Codec::Constant {
                    value: constant.to_string(),
                },
                owner: Some("employer".into()),
                constraints: Constraints {
                    required: true,
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            }));
        } else {
            collect_employment_rules(&path, rule, out)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 2. XML Display Definition (`*.view.json`) Adapter
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct XmlViewDef {
    version: u32,
    title: String,
    root: XmlViewRoot,
    #[serde(default)]
    namespaces: BTreeMap<String, String>,
    entries: Vec<XmlViewEntry>,
}

#[derive(Deserialize)]
struct XmlViewRoot {
    namespace: String,
    name: String,
    #[serde(default)]
    attributes: BTreeMap<String, String>,
    #[serde(default)]
    elements: Vec<XmlElementSelector>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum XmlViewEntry {
    Field {
        path: Vec<String>,
        label: String,
        #[serde(default)]
        group_digits: bool,
    },
    Group {
        path: Vec<String>,
        label: String,
        entries: Vec<XmlViewEntry>,
    },
}

/// Compiles an existing `*.view.json` XML preview definition into a read-only [`BindingSpec`].
pub fn from_xml_view_json(bytes: &[u8]) -> Result<BindingSpec, String> {
    let def: XmlViewDef =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid *.view.json: {e}"))?;
    if def.version != 1 {
        return Err(format!("Unsupported *.view.json version {}", def.version));
    }

    let nodes = def
        .entries
        .into_iter()
        .map(compile_xml_entry)
        .collect::<Vec<_>>();

    Ok(BindingSpec {
        id: format!("xml-view:{}", def.root.name),
        version: def.version.to_string(),
        title: def.title,
        format: DocumentFormat::Xml,
        capability: Capability::ReadOnly,
        matcher: DocumentMatcher {
            xml_root: Some(XmlRootMatcher {
                namespace: def.root.namespace,
                name: def.root.name,
                attributes: def.root.attributes,
                elements: def.root.elements,
            }),
            xml_namespaces: def.namespaces,
            ..DocumentMatcher::default()
        },
        boundaries: BoundaryRules::default(),
        nodes,
    })
}

fn compile_xml_entry(entry: XmlViewEntry) -> BindingNode {
    match entry {
        XmlViewEntry::Field {
            path,
            label,
            group_digits,
        } => BindingNode::Field(FieldBinding {
            path: label.clone(),
            label,
            anchors: vec![Anchor::XmlPath(path)],
            codec: if group_digits {
                Codec::Integer
            } else {
                Codec::Text {
                    preserve_leading_zeros: true,
                }
            },
            owner: None,
            constraints: Constraints::default(),
            unsupported_anchors: Vec::new(),
        }),
        XmlViewEntry::Group {
            path,
            label,
            entries,
        } => BindingNode::Group(GroupBinding {
            path: label.clone(),
            label,
            container: Anchor::XmlPath(path),
            children: entries.into_iter().map(compile_xml_entry).collect(),
        }),
    }
}

// ---------------------------------------------------------------------------
// 3. OKF `FormMapping` (`form_assist.rs`) Adapter
// ---------------------------------------------------------------------------

/// Compiles an existing [`FormMapping`] from `form_assist` into a bidirectional [`BindingSpec`].
pub fn from_form_mapping(mapping: &FormMapping) -> BindingSpec {
    let format = match mapping.target_format.to_ascii_lowercase().as_str() {
        "docx" => DocumentFormat::Docx,
        "pdf" => DocumentFormat::Pdf,
        "html" => DocumentFormat::Html,
        "md" | "markdown" => DocumentFormat::Markdown,
        _ => DocumentFormat::Xlsx,
    };

    let cell_anchors = mapping
        .matcher
        .anchors
        .iter()
        .map(|a| CellAnchorMatch {
            cell: a.cell.clone(),
            contains: a.contains.clone(),
        })
        .collect();

    let nodes = mapping
        .fields
        .iter()
        .map(|f| {
            let (anchors, codec) = match &f.target {
                FormTarget::Cell(addr) => {
                    (vec![Anchor::XlsxCell(addr.clone())], scalar_codec(f.value_type))
                }
                FormTarget::DefinedName(name) => (
                    vec![Anchor::XlsxDefinedName(name.clone())],
                    scalar_codec(f.value_type),
                ),
                FormTarget::SplitDateYmd { year, month, day } => (
                    vec![
                        Anchor::XlsxCell(year.clone()),
                        Anchor::XlsxCell(month.clone()),
                        Anchor::XlsxCell(day.clone()),
                    ],
                    Codec::SplitDateYmd,
                ),
                FormTarget::SplitDateEra {
                    era,
                    year,
                    month,
                    day,
                } => {
                    let mut a = Vec::new();
                    if let Some(e) = era {
                        a.push(Anchor::XlsxCell(e.clone()));
                    }
                    a.push(Anchor::XlsxCell(year.clone()));
                    a.push(Anchor::XlsxCell(month.clone()));
                    a.push(Anchor::XlsxCell(day.clone()));
                    (
                        a,
                        Codec::SplitDateEra {
                            has_era_anchor: era.is_some(),
                        },
                    )
                }
                FormTarget::RadioMark {
                    checked,
                    unchecked,
                    options,
                } => (
                    Vec::new(),
                    Codec::RadioMark {
                        checked: checked.clone(),
                        unchecked: unchecked.clone(),
                        options: options
                            .iter()
                            .map(|(k, v)| (k.clone(), Anchor::XlsxCell(v.clone())))
                            .collect(),
                    },
                ),
                FormTarget::SplitDigits { cells, lengths } => (
                    cells.iter().map(|c| Anchor::XlsxCell(c.clone())).collect(),
                    Codec::SplitDigits {
                        lengths: lengths.clone(),
                    },
                ),
            };
            BindingNode::Field(FieldBinding {
                path: f.id.clone(),
                label: f.label.clone(),
                anchors,
                codec,
                owner: None,
                constraints: Constraints {
                    required: f.required,
                    max_chars: f.max_chars,
                    ..Constraints::default()
                },
                unsupported_anchors: Vec::new(),
            })
        })
        .collect();

    BindingSpec {
        id: mapping.form_id.clone(),
        version: mapping
            .form_version
            .clone()
            .unwrap_or_else(|| "1".to_string()),
        title: mapping.title.clone(),
        format,
        capability: Capability::ReadWrite,
        matcher: DocumentMatcher {
            template_sha256: mapping.matcher.template_sha256.clone(),
            sheet: mapping.matcher.sheet.clone(),
            cell_anchors,
            ..DocumentMatcher::default()
        },
        boundaries: BoundaryRules::default(),
        nodes,
    }
}

fn scalar_codec(vt: FormValueType) -> Codec {
    match vt {
        FormValueType::Text | FormValueType::Enum => Codec::Text {
            preserve_leading_zeros: true,
        },
        FormValueType::Date => Codec::DateIso,
        FormValueType::DateJa => Codec::DateJa,
        FormValueType::Integer => Codec::Integer,
        FormValueType::Bool => Codec::Bool,
    }
}

// ---------------------------------------------------------------------------
// 4. `docx_form` Definition (`form.yaml` / `form.json`) Adapter
// ---------------------------------------------------------------------------

/// Compiles a `docx_form` form definition (`form.yaml` / `form.json`) into [`BindingSpec`].
pub fn from_form_template_def(def: &Value, format: DocumentFormat) -> Result<BindingSpec, String> {
    let obj = def
        .as_object()
        .ok_or_else(|| "Form template definition must be an object".to_string())?;
    let form_meta = obj
        .get("form")
        .and_then(Value::as_object)
        .ok_or_else(|| "Missing 'form' metadata object".to_string())?;
    let id = form_meta
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing 'form.id'".to_string())?
        .to_string();
    let version = form_meta
        .get("version")
        .map(|v| {
            v.as_u64()
                .map(|n| n.to_string())
                .or_else(|| v.as_str().map(str::to_string))
                .unwrap_or_else(|| "1".to_string())
        })
        .unwrap_or_else(|| "1".to_string());
    let template_sha256 = obj
        .get("templateSha256")
        .and_then(Value::as_str)
        .map(str::to_string);

    let fields = obj
        .get("fields")
        .and_then(Value::as_object)
        .ok_or_else(|| "Missing 'fields' map".to_string())?;

    let mut nodes = Vec::with_capacity(fields.len());
    for (field_id, spec_val) in fields {
        let (kind, max_chars) = match spec_val {
            Value::String(s) => (s.as_str(), None),
            Value::Object(m) => (
                m.get("type").and_then(Value::as_str).unwrap_or("text"),
                m.get("maxChars")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok()),
            ),
            _ => return Err(format!("Invalid field spec for '{field_id}'")),
        };
        let (codec, min_int) = match kind {
            "date-ja" => (Codec::DateJa, None),
            "nonnegative-integer" => (Codec::Integer, Some(0)),
            "number" | "integer" => (Codec::Integer, None),
            _ => (
                Codec::Text {
                    preserve_leading_zeros: true,
                },
                None,
            ),
        };
        let anchor = match format {
            DocumentFormat::Docx => Anchor::DocxSdt(format!("ibis.form.{field_id}")),
            DocumentFormat::Pdf => Anchor::PdfAcroField(field_id.clone()),
            DocumentFormat::Html | DocumentFormat::Markdown => {
                Anchor::TemplateMarker(field_id.clone())
            }
            _ => Anchor::XlsxDefinedName(field_id.clone()),
        };
        nodes.push(BindingNode::Field(FieldBinding {
            path: field_id.clone(),
            label: field_id.clone(),
            anchors: vec![anchor],
            codec,
            owner: None,
            constraints: Constraints {
                required: false,
                max_chars,
                min_int,
                ..Constraints::default()
            },
            unsupported_anchors: Vec::new(),
        }));
    }

    Ok(BindingSpec {
        id: id.clone(),
        version,
        title: id,
        format,
        capability: Capability::ReadWrite,
        matcher: DocumentMatcher {
            template_sha256,
            ..DocumentMatcher::default()
        },
        boundaries: BoundaryRules::default(),
        nodes,
    })
}

/// Compiles a `docx_form` `claims.yaml` mapping into a [`super::Crosswalk`].
pub fn from_claims_def(def: &Value) -> Result<super::Crosswalk, String> {
    let obj = def
        .as_object()
        .ok_or_else(|| "Claims definition must be an object".to_string())?;
    let id = obj
        .get("form")
        .and_then(|f| f.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("claims")
        .to_string();
    let claims = obj
        .get("claims")
        .and_then(Value::as_object)
        .ok_or_else(|| "Missing 'claims' mapping".to_string())?;
    let mut mappings = BTreeMap::new();
    for (claim_key, field_val) in claims {
        let field_path = field_val
            .as_str()
            .ok_or_else(|| format!("Claim '{claim_key}' must map to a string field path"))?;
        mappings.insert(claim_key.clone(), field_path.to_string());
    }
    Ok(super::Crosswalk { id, mappings })
}
