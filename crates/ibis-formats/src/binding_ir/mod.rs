// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Unified Bidirectional Binding IR (`BindingSpec`).
//!
//! Bridges human-facing document formats (XLSX, XML, DOCX, PDF, HTML, Markdown) and
//! deterministic machine-readable JSON payloads with field-level provenance, explicit
//! boundary guards (`excluded` / `unsupported`), bounded slot overflow checks, and
//! Draft 2020-12 JSON Schema generation.

pub mod adapters;
pub mod docx;
pub mod pdf;
pub mod vault;
pub mod xlsx;
pub mod xml;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use unicode_segmentation::UnicodeSegmentation;

pub use adapters::{
    from_claims_def, from_employment_mapping_json, from_form_mapping, from_form_template_def,
    from_xml_view_json,
};
pub use docx::{build_flow_apply_commands, extract_flow, plan_apply_flow};
pub use pdf::{apply_pdf_plan, extract_pdf, plan_apply_pdf};
pub use vault::{
    VaultExtractedSource, aggregate_vault_sources, extract_vault_source_bytes,
    is_vault_binding_spec_path, load_vault_binding_spec, score_binding_spec_for_sheet,
};
pub use xlsx::{build_sheet_apply_command, extract_sheet, plan_apply_sheet};
pub use xml::extract_xml;

// ---------------------------------------------------------------------------
// 1. Core Specification Types
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentFormat {
    Xlsx,
    Docx,
    Pdf,
    Html,
    Markdown,
    Xml,
    Json,
    SdJwt,
    Mdoc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    ReadOnly,
    ReadWrite,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellAnchorMatch {
    pub cell: String,
    pub contains: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlElementSelector {
    pub path: Vec<String>,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlRootMatcher {
    pub namespace: String,
    pub name: String,
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
    #[serde(default)]
    pub elements: Vec<XmlElementSelector>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentMatcher {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cell_anchors: Vec<CellAnchorMatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xml_root: Option<XmlRootMatcher>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub xml_namespaces: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExcludedRegion {
    pub anchor: Anchor,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryRules {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<ExcludedRegion>,
}

/// Top-level bidirectional binding contract between a document format and canonical JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingSpec {
    pub id: String,
    pub version: String,
    pub title: String,
    pub format: DocumentFormat,
    pub capability: Capability,
    #[serde(default)]
    pub matcher: DocumentMatcher,
    #[serde(default)]
    pub boundaries: BoundaryRules,
    pub nodes: Vec<BindingNode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BindingNode {
    Field(FieldBinding),
    Group(GroupBinding),
    SlotTable(SlotTableBinding),
    OneOf(OneOfBinding),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldBinding {
    /// Dot-separated canonical JSON path (e.g. `"employment.certification_date"`).
    pub path: String,
    pub label: String,
    /// One or more target anchors (multi-anchor supports writing one field to several places).
    #[serde(default)]
    pub anchors: Vec<Anchor>,
    pub codec: Codec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default)]
    pub constraints: Constraints,
    /// Anchors whose non-empty presence signals an unsupported option (`NeedsReview`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsupported_anchors: Vec<Anchor>,
}

/// Repeating structured group (e.g. XML `<WCE00000>` lines or JSON arrays).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupBinding {
    pub path: String,
    pub label: String,
    pub container: Anchor,
    pub children: Vec<BindingNode>,
}

/// Fixed-capacity slot table (e.g. 4 life-insurance rows on an NTA deduction form).
///
/// Extraction reads non-empty slots into a JSON array. Applying assigns items sequentially
/// into slots and emits [`DiagnosticKind::SlotOverflow`] instead of truncating when input
/// length exceeds `slots.len()`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotTableBinding {
    pub path: String,
    pub label: String,
    /// Optional filter on source array items before assigning to slots (e.g. `("category", "general_life")`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_equals: Option<(String, String)>,
    pub slots: Vec<SlotRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotRow {
    pub fields: Vec<FieldBinding>,
}

/// Mutually exclusive sections (e.g. fixed vs. variable work schedule in Employment Certificate).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OneOfBinding {
    /// Object path under which the chosen branch lives (e.g. `"work_schedule"`).
    pub path: String,
    pub label: String,
    /// Key inside `path` holding the branch discriminator (e.g. `"kind"`).
    pub discriminator: String,
    pub branches: Vec<OneOfBranch>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OneOfBranch {
    pub name: String,
    pub nodes: Vec<BindingNode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Anchor {
    XlsxCell(String),
    XlsxRange(String),
    XlsxDefinedName(String),
    XlsxControl(String),
    DocxSdt(String),
    PdfAcroField(String),
    TemplateMarker(String),
    XmlPath(Vec<String>),
    JsonPointer(String),
}

impl Anchor {
    pub fn summary(&self) -> String {
        match self {
            Self::XlsxCell(s) => s.clone(),
            Self::XlsxRange(s) => s.clone(),
            Self::XlsxDefinedName(s) => format!("name:{s}"),
            Self::XlsxControl(s) => format!("ctrl:{s}"),
            Self::DocxSdt(s) => format!("sdt:{s}"),
            Self::PdfAcroField(s) => format!("pdf:{s}"),
            Self::TemplateMarker(s) => format!("{{{{{s}}}}}"),
            Self::XmlPath(segs) => segs.join("/"),
            Self::JsonPointer(p) => p.clone(),
        }
    }
}

/// Closed, deterministic, non-Turing-complete set of bidirectional codecs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Codec {
    Text {
        #[serde(default)]
        preserve_leading_zeros: bool,
    },
    Integer,
    Bool,
    Constant {
        value: String,
    },
    DateIso,
    DateJa,
    SplitDateYmd,
    SplitDateEra {
        #[serde(default)]
        has_era_anchor: bool,
    },
    RadioMark {
        checked: String,
        unchecked: String,
        options: BTreeMap<String, Anchor>,
    },
    SplitDigits {
        lengths: Vec<usize>,
    },
    CodeMap {
        map: BTreeMap<String, String>,
        #[serde(default)]
        fallback_raw: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Constraints {
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_int: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_int: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_values: Vec<String>,
}

// ---------------------------------------------------------------------------
// 2. Runtime Payload, Provenance, Diagnostics & Diff Plan
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustLevel {
    Manual,
    VaultProfile,
    Extracted,
    DocSignedUnchecked,
    VcVerified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub source_id: String,
    pub source_sha256: String,
    pub anchor: String,
    pub trust: TrustLevel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiagnosticKind {
    MissingRequired,
    InvalidValue,
    TooLong { chars: usize, max: usize },
    UnsupportedOption,
    AmbiguousBranch { filled: Vec<String> },
    SlotOverflow { capacity: usize, actual: usize },
    BlockedTarget,
    ExcludedRegion,
    Undisclosed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub path: String,
    pub label: String,
    pub kind: DiagnosticKind,
    pub message: String,
}

/// Canonical JSON payload accompanied by field-level provenance and validation diagnostics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentPayload {
    pub spec_id: String,
    pub data: Value,
    pub provenance: BTreeMap<String, Provenance>,
    pub diagnostics: Vec<Diagnostic>,
}

impl DocumentPayload {
    pub fn is_valid(&self) -> bool {
        self.diagnostics.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldPlanStatus {
    Ready,
    Occupied,
    MissingSource,
    BlockedTarget,
    InvalidValue,
    Overflow,
    NeedsReview,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedField {
    pub path: String,
    pub label: String,
    pub anchor_summary: String,
    pub current_display: String,
    pub proposed_display: Option<String>,
    pub proposed_value: Option<Value>,
    pub provenance: Option<Provenance>,
    pub status: FieldPlanStatus,
    pub char_count: usize,
    pub max_chars: Option<usize>,
    /// Resolved cell edits (for XLSX) kept inside the plan so `apply` is deterministic.
    #[serde(skip)]
    pub(crate) cell_edits: Vec<(u32, u32, ibis_doc_model::sheet::CellValue)>,
    /// Resolved named text edits (for PDF AcroForm / DOCX controls) kept inside the plan.
    #[serde(skip)]
    pub(crate) text_edits: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPlan {
    pub spec_id: String,
    pub preview_id: String,
    pub fields: Vec<PlannedField>,
    pub diagnostics: Vec<Diagnostic>,
    pub ready_count: usize,
    pub occupied_count: usize,
    pub blocked_count: usize,
    pub overflow_count: usize,
}

impl DiffPlan {
    pub fn has_blocking_diagnostics(&self) -> bool {
        self.diagnostics.iter().any(|d| {
            matches!(
                d.kind,
                DiagnosticKind::TooLong { .. }
                    | DiagnosticKind::SlotOverflow { .. }
                    | DiagnosticKind::InvalidValue
                    | DiagnosticKind::AmbiguousBranch { .. }
                    | DiagnosticKind::UnsupportedOption
            )
        })
    }
}

// ---------------------------------------------------------------------------
// 3. JSON Path, Grapheme Count & Multi-Payload Aggregation Helpers
// ---------------------------------------------------------------------------

/// Counts grapheme clusters excluding `\r` and `\n`, matching `form_template.rs`.
pub fn count_display_graphemes(text: &str) -> usize {
    text.graphemes(true)
        .filter(|g| *g != "\n" && *g != "\r" && *g != "\r\n")
        .count()
}

pub fn json_get_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return Some(root);
    }
    let mut cur = root;
    for seg in path.split('.') {
        cur = match cur {
            Value::Object(map) => map.get(seg)?,
            Value::Array(arr) => arr.get(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

pub fn json_set_path(root: &mut Value, path: &str, value: Value) {
    if path.is_empty() {
        *root = value;
        return;
    }
    let segments: Vec<&str> = path.split('.').collect();
    set_segments(root, &segments, value);
}

fn set_segments(node: &mut Value, segments: &[&str], value: Value) {
    let Some((head, tail)) = segments.split_first() else {
        *node = value;
        return;
    };
    if !node.is_object() {
        *node = Value::Object(Map::new());
    }
    let map = node.as_object_mut().expect("object ensured above");
    if tail.is_empty() {
        map.insert((*head).to_string(), value);
    } else {
        let child = map
            .entry((*head).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        set_segments(child, tail, value);
    }
}

/// Aggregates multiple extracted [`DocumentPayload`]s into one combined payload.
///
/// Array fields at the same path (e.g. `"items"` from multiple e-Tax XML certificates)
/// are concatenated in input order while preserving per-element provenance (`items.0.amount`,
/// `items.1.amount`, ...). Scalar fields prefer higher [`TrustLevel`] and otherwise keep the
/// first non-empty value.
pub fn aggregate_payloads(spec_id: impl Into<String>, payloads: &[&DocumentPayload]) -> DocumentPayload {
    let mut combined_data = Value::Object(Map::new());
    let mut combined_prov: BTreeMap<String, Provenance> = BTreeMap::new();
    let mut combined_diags: Vec<Diagnostic> = Vec::new();

    for payload in payloads {
        combined_diags.extend(payload.diagnostics.iter().cloned());
        if let Some(obj) = payload.data.as_object() {
            merge_object(
                "",
                obj,
                &payload.provenance,
                &mut combined_data,
                &mut combined_prov,
            );
        }
    }

    DocumentPayload {
        spec_id: spec_id.into(),
        data: combined_data,
        provenance: combined_prov,
        diagnostics: combined_diags,
    }
}

/// Lightweight path remapping between two form/claim schemas without a global ontology.
///
/// Maps `target_path -> source_path` (matching `claims.yaml` in `docx_form`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crosswalk {
    pub id: String,
    pub mappings: BTreeMap<String, String>,
}

/// Projects `source` payload into a new [`DocumentPayload`] with remapped paths while
/// preserving per-field [`Provenance`].
pub fn apply_crosswalk(source: &DocumentPayload, crosswalk: &Crosswalk) -> DocumentPayload {
    let mut data = Value::Object(Map::new());
    let mut provenance = BTreeMap::new();
    let mut diagnostics = Vec::new();

    for (target_path, source_path) in &crosswalk.mappings {
        match json_get_path(&source.data, source_path) {
            Some(val) => {
                json_set_path(&mut data, target_path, val.clone());
                if let Some(prov) = source.provenance.get(source_path) {
                    provenance.insert(target_path.clone(), prov.clone());
                }
            }
            None => {
                diagnostics.push(Diagnostic {
                    path: target_path.clone(),
                    label: target_path.clone(),
                    kind: DiagnosticKind::MissingRequired,
                    message: format!(
                        "Crosswalk '{}' could not find source path '{source_path}'",
                        crosswalk.id
                    ),
                });
            }
        }
    }

    DocumentPayload {
        spec_id: crosswalk.id.clone(),
        data,
        provenance,
        diagnostics,
    }
}

fn merge_object(
    prefix: &str,
    src: &Map<String, Value>,
    src_prov: &BTreeMap<String, Provenance>,
    dst_root: &mut Value,
    dst_prov: &mut BTreeMap<String, Provenance>,
) {
    for (k, v) in src {
        let full_path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            Value::Array(items) => {
                let existing_len = match json_get_path(dst_root, &full_path) {
                    Some(Value::Array(arr)) => arr.len(),
                    _ => 0,
                };
                let mut merged = match json_get_path(dst_root, &full_path) {
                    Some(Value::Array(arr)) => arr.clone(),
                    _ => Vec::new(),
                };
                for (i, item) in items.iter().enumerate() {
                    let new_idx = existing_len + i;
                    merged.push(item.clone());
                    let old_prefix = format!("{full_path}.{i}");
                    let new_prefix = format!("{full_path}.{new_idx}");
                    for (pk, pv) in src_prov {
                        if pk == &old_prefix {
                            dst_prov.insert(new_prefix.clone(), pv.clone());
                        } else if let Some(rest) = pk.strip_prefix(&format!("{old_prefix}.")) {
                            dst_prov.insert(format!("{new_prefix}.{rest}"), pv.clone());
                        }
                    }
                }
                json_set_path(dst_root, &full_path, Value::Array(merged));
            }
            Value::Object(child) => {
                merge_object(&full_path, child, src_prov, dst_root, dst_prov);
            }
            scalar => {
                let incoming_prov = src_prov.get(&full_path);
                let replace = match (json_get_path(dst_root, &full_path), dst_prov.get(&full_path)) {
                    (None, _) => true,
                    (Some(_), Some(cur_p)) => incoming_prov.is_some_and(|p| p.trust > cur_p.trust),
                    (Some(_), None) => incoming_prov.is_some(),
                };
                if replace {
                    json_set_path(dst_root, &full_path, scalar.clone());
                    if let Some(p) = incoming_prov {
                        dst_prov.insert(full_path, p.clone());
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Draft 2020-12 JSON Schema Compiler
// ---------------------------------------------------------------------------

/// Generates a Draft 2020-12 JSON Schema directly from a [`BindingSpec`].
pub fn to_json_schema(spec: &BindingSpec) -> Value {
    let mut base_props = Map::new();
    let mut base_req: Vec<String> = Vec::new();
    let mut one_ofs: Vec<&OneOfBinding> = Vec::new();

    for node in &spec.nodes {
        match node {
            BindingNode::OneOf(oo) => one_ofs.push(oo),
            other => insert_node_schema(other, &mut base_props, &mut base_req),
        }
    }

    if one_ofs.len() == 1 {
        let oo = one_ofs[0];
        let mut variants = Vec::new();
        for branch in &oo.branches {
            let mut props = base_props.clone();
            let mut req = base_req.clone();

            let mut branch_props = Map::new();
            let mut branch_req = Vec::new();
            branch_props.insert(oo.discriminator.clone(), json!({"const": branch.name}));
            branch_req.push(oo.discriminator.clone());
            for child in &branch.nodes {
                insert_node_schema(child, &mut branch_props, &mut branch_req);
            }
            let branch_obj = json!({
                "type": "object",
                "properties": Value::Object(branch_props),
                "required": branch_req,
                "additionalProperties": false
            });
            insert_nested_schema(&oo.path, branch_obj, true, &mut props, &mut req);
            variants.push(json!({
                "type": "object",
                "properties": Value::Object(props),
                "required": req,
                "additionalProperties": false
            }));
        }
        return json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": format!("{} v{}", spec.title, spec.version),
            "oneOf": variants
        });
    }

    for oo in one_ofs {
        let mut branch_schemas = Vec::new();
        for branch in &oo.branches {
            let mut bp = Map::new();
            let mut br = Vec::new();
            bp.insert(oo.discriminator.clone(), json!({"const": branch.name}));
            br.push(oo.discriminator.clone());
            for child in &branch.nodes {
                insert_node_schema(child, &mut bp, &mut br);
            }
            branch_schemas.push(json!({
                "type": "object",
                "properties": Value::Object(bp),
                "required": br,
                "additionalProperties": false
            }));
        }
        insert_nested_schema(
            &oo.path,
            json!({ "oneOf": branch_schemas }),
            true,
            &mut base_props,
            &mut base_req,
        );
    }

    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": format!("{} v{}", spec.title, spec.version),
        "type": "object",
        "properties": Value::Object(base_props),
        "required": base_req,
        "additionalProperties": false
    })
}

fn insert_node_schema(node: &BindingNode, props: &mut Map<String, Value>, req: &mut Vec<String>) {
    match node {
        BindingNode::Field(f) => {
            let s = field_schema(f);
            insert_nested_schema(&f.path, s, f.constraints.required, props, req);
        }
        BindingNode::Group(g) => {
            let mut item_props = Map::new();
            let mut item_req = Vec::new();
            for child in &g.children {
                insert_node_schema(child, &mut item_props, &mut item_req);
            }
            let arr = json!({
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": Value::Object(item_props),
                    "required": item_req,
                    "additionalProperties": false
                }
            });
            insert_nested_schema(&g.path, arr, false, props, req);
        }
        BindingNode::SlotTable(st) => {
            let mut item_props = Map::new();
            let mut item_req = Vec::new();
            if let Some(first) = st.slots.first() {
                for f in &first.fields {
                    insert_nested_schema(&f.path, field_schema(f), f.constraints.required, &mut item_props, &mut item_req);
                }
            }
            let arr = json!({
                "type": "array",
                "maxItems": st.slots.len(),
                "items": {
                    "type": "object",
                    "properties": Value::Object(item_props),
                    "required": item_req,
                    "additionalProperties": false
                }
            });
            insert_nested_schema(&st.path, arr, false, props, req);
        }
        BindingNode::OneOf(_) => {}
    }
}

fn field_schema(f: &FieldBinding) -> Value {
    match &f.codec {
        Codec::Text { .. } | Codec::SplitDigits { .. } => {
            let mut m = Map::new();
            m.insert("type".into(), json!("string"));
            if f.constraints.required {
                m.insert("pattern".into(), json!(r"\S"));
            }
            if let Some(max) = f.constraints.max_chars {
                m.insert("maxLength".into(), json!(max));
            }
            if !f.constraints.allowed_values.is_empty() {
                m.insert("enum".into(), json!(f.constraints.allowed_values));
            }
            Value::Object(m)
        }
        Codec::Integer => {
            let mut m = Map::new();
            m.insert("type".into(), json!("integer"));
            if let Some(min) = f.constraints.min_int {
                m.insert("minimum".into(), json!(min));
            }
            if let Some(max) = f.constraints.max_int {
                m.insert("maximum".into(), json!(max));
            }
            Value::Object(m)
        }
        Codec::Bool => json!({"type": "boolean"}),
        Codec::Constant { value } => json!({"const": value}),
        Codec::DateIso | Codec::DateJa | Codec::SplitDateYmd | Codec::SplitDateEra { .. } => {
            json!({"type": "string", "format": "date"})
        }
        Codec::RadioMark { options, .. } => {
            let keys: Vec<&String> = options.keys().collect();
            json!({"enum": keys})
        }
        Codec::CodeMap { map, fallback_raw } => {
            if *fallback_raw {
                json!({"type": "string"})
            } else {
                let mut vals: Vec<&String> = map.values().collect();
                vals.sort();
                vals.dedup();
                json!({"enum": vals})
            }
        }
    }
}

fn insert_nested_schema(
    path: &str,
    schema: Value,
    required: bool,
    props: &mut Map<String, Value>,
    req: &mut Vec<String>,
) {
    let segs: Vec<&str> = path.split('.').collect();
    insert_nested_segments(&segs, schema, required, props, req);
}

fn insert_nested_segments(
    segs: &[&str],
    schema: Value,
    required: bool,
    props: &mut Map<String, Value>,
    req: &mut Vec<String>,
) {
    let Some((head, tail)) = segs.split_first() else {
        return;
    };
    if tail.is_empty() {
        props.insert((*head).to_string(), schema);
        if required && !req.iter().any(|r| r == head) {
            req.push((*head).to_string());
        }
        return;
    }
    let entry = props.entry((*head).to_string()).or_insert_with(|| {
        json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": false
        })
    });
    if required && !req.iter().any(|r| r == head) {
        req.push((*head).to_string());
    }
    if let Some(obj) = entry.as_object_mut() {
        let mut child_props = obj
            .remove("properties")
            .and_then(|v| match v {
                Value::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default();
        let mut child_req: Vec<String> = obj
            .remove("required")
            .and_then(|v| match v {
                Value::Array(arr) => Some(
                    arr.into_iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect(),
                ),
                _ => None,
            })
            .unwrap_or_default();
        insert_nested_segments(tail, schema, required, &mut child_props, &mut child_req);
        obj.insert("properties".into(), Value::Object(child_props));
        obj.insert("required".into(), json!(child_req));
    }
}
