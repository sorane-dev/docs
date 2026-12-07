// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::collections::{BTreeMap, BTreeSet};

use ibis_doc_model::sheet::cell_name;
use ibis_doc_model::sheet_calc::sheet_of_slide;
use ibis_doc_model::{Presentation, SlideId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::sheet_eval::value_as_display_string;

// ---------------------------------------------------------------------------
// 3. External Form Mapping (`type: form-mapping`) & Target Transforms
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormAnchor {
    pub cell: String,
    pub contains: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormMatch {
    pub template_sha256: Option<String>,
    pub sheet: Option<String>,
    pub anchors: Vec<FormAnchor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormTarget {
    Cell(String),
    DefinedName(String),
    SplitDateYmd {
        year: String,
        month: String,
        day: String,
    },
    SplitDateEra {
        era: Option<String>,
        year: String,
        month: String,
        day: String,
    },
    RadioMark {
        checked: String,
        unchecked: String,
        options: BTreeMap<String, String>,
    },
    SplitDigits {
        cells: Vec<String>,
        lengths: Vec<usize>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormSourceRef {
    Profile(String),
    Credential(String),
    Any(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormValueType {
    #[default]
    Text,
    Date,
    DateJa,
    Integer,
    Bool,
    Enum,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormField {
    pub id: String,
    pub label: String,
    pub target: FormTarget,
    pub sources: Vec<FormSourceRef>,
    pub value_type: FormValueType,
    pub required: bool,
    pub max_chars: Option<usize>,
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormMapping {
    pub path: String,
    pub form_id: String,
    pub form_version: Option<String>,
    pub title: String,
    pub target_format: String,
    pub matcher: FormMatch,
    pub fields: Vec<FormField>,
    /// True if auto-synthesized from worksheet DefinedNames rather than a Vault `.form-map.md`.
    pub synthesized: bool,
}

fn parse_target_value(val: &Value) -> Option<FormTarget> {
    if let Some(cell) = val.as_str() {
        let trimmed = cell.trim();
        if !trimmed.is_empty() {
            return Some(FormTarget::Cell(trimmed.to_string()));
        }
    }
    let obj = val.as_object()?;
    if let Some(cell) = obj.get("cell").and_then(Value::as_str) {
        return Some(FormTarget::Cell(cell.trim().to_string()));
    }
    if let Some(name) = obj.get("name").and_then(Value::as_str) {
        return Some(FormTarget::DefinedName(name.trim().to_string()));
    }
    if let Some(ymd) = obj.get("split_date_ymd").and_then(Value::as_object) {
        return Some(FormTarget::SplitDateYmd {
            year: ymd.get("year")?.as_str()?.trim().to_string(),
            month: ymd.get("month")?.as_str()?.trim().to_string(),
            day: ymd.get("day")?.as_str()?.trim().to_string(),
        });
    }
    if let Some(era_obj) = obj.get("split_date_era").and_then(Value::as_object) {
        return Some(FormTarget::SplitDateEra {
            era: era_obj
                .get("era")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string()),
            year: era_obj.get("year")?.as_str()?.trim().to_string(),
            month: era_obj.get("month")?.as_str()?.trim().to_string(),
            day: era_obj.get("day")?.as_str()?.trim().to_string(),
        });
    }
    if let Some(radio) = obj.get("radio_mark").and_then(Value::as_object) {
        let checked = radio
            .get("checked")
            .and_then(Value::as_str)
            .unwrap_or("☑")
            .to_string();
        let unchecked = radio
            .get("unchecked")
            .and_then(Value::as_str)
            .unwrap_or("□")
            .to_string();
        let opts_obj = radio.get("options")?.as_object()?;
        let mut options = BTreeMap::new();
        for (k, v) in opts_obj {
            if let Some(cell) = v.as_str() {
                options.insert(k.clone(), cell.trim().to_string());
            }
        }
        if !options.is_empty() {
            return Some(FormTarget::RadioMark {
                checked,
                unchecked,
                options,
            });
        }
    }
    if let Some(digits) = obj.get("split_digits").and_then(Value::as_object) {
        let cells: Vec<String> = digits
            .get("cells")?
            .as_array()?
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .collect();
        let lengths: Vec<usize> = digits
            .get("lengths")?
            .as_array()?
            .iter()
            .filter_map(|v| v.as_u64().map(|n| n as usize))
            .collect();
        if !cells.is_empty() && cells.len() == lengths.len() {
            return Some(FormTarget::SplitDigits { cells, lengths });
        }
    }
    None
}

fn parse_sources_value(val: Option<&Value>, fallback_id: &str) -> Vec<FormSourceRef> {
    let mut out = Vec::new();
    if let Some(arr) = val.and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.as_str() {
                out.push(FormSourceRef::Any(s.trim().to_string()));
            } else if let Some(obj) = item.as_object() {
                if let Some(p) = obj.get("profile").and_then(Value::as_str) {
                    out.push(FormSourceRef::Profile(p.trim().to_string()));
                }
                if let Some(c) = obj.get("credential").and_then(Value::as_str) {
                    out.push(FormSourceRef::Credential(c.trim().to_string()));
                }
                if let Some(a) = obj.get("any").and_then(Value::as_str) {
                    out.push(FormSourceRef::Any(a.trim().to_string()));
                }
            }
        }
    }
    if out.is_empty() {
        out.push(FormSourceRef::Any(fallback_id.to_string()));
    }
    out
}

fn parse_value_type(raw: Option<&str>) -> FormValueType {
    match raw.map(str::trim).unwrap_or("text").to_ascii_lowercase().as_str() {
        "date" => FormValueType::Date,
        "date-ja" | "date_ja" => FormValueType::DateJa,
        "integer" | "int" | "number" => FormValueType::Integer,
        "bool" | "boolean" => FormValueType::Bool,
        "enum" => FormValueType::Enum,
        _ => FormValueType::Text,
    }
}

/// Parses an OKF `type: form-mapping` Markdown note into a [`FormMapping`].
pub fn parse_form_mapping_markdown(path: &str, text: &str) -> Option<FormMapping> {
    let fm = crate::okf::frontmatter_map(text).ok()??;
    let doc_type = fm.get("type")?.as_str()?.trim();
    if !doc_type.eq_ignore_ascii_case("form-mapping") {
        return None;
    }
    let ext = fm.get("x-sorane-form-mapping")?.as_object()?;
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".md")
        .trim_end_matches(".form-map")
        .to_string();
    let title = fm
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&stem)
        .to_string();
    let form_id = ext
        .get("form_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&stem)
        .to_string();
    let form_version = ext
        .get("form_version")
        .and_then(|v| match v {
            Value::String(s) => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .filter(|s| !s.is_empty());
    let target_format = ext
        .get("format")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "xlsx".to_string());

    let mut matcher = FormMatch::default();
    if let Some(m) = ext.get("match").and_then(Value::as_object) {
        matcher.template_sha256 = m
            .get("template_sha256")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('<'))
            .map(str::to_ascii_lowercase);
        matcher.sheet = m
            .get("sheet")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(anchors) = m.get("anchors").and_then(Value::as_array) {
            for a in anchors {
                if let Some(obj) = a.as_object()
                    && let (Some(cell), Some(contains)) = (
                        obj.get("cell").and_then(Value::as_str),
                        obj.get("contains").and_then(Value::as_str),
                    )
                {
                    matcher.anchors.push(FormAnchor {
                        cell: cell.trim().to_string(),
                        contains: contains.to_string(),
                    });
                }
            }
        }
    }

    let mut fields = Vec::new();
    if let Some(arr) = ext.get("fields").and_then(Value::as_array) {
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let Some(id) = obj.get("id").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            let Some(target) = obj.get("target").and_then(parse_target_value) else {
                continue;
            };
            let label = obj
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_string();
            let sources = parse_sources_value(obj.get("sources"), id);
            let value_type = parse_value_type(obj.get("value_type").and_then(Value::as_str));
            let required = obj.get("required").and_then(Value::as_bool).unwrap_or(false);
            let max_chars = obj
                .get("max_chars")
                .and_then(Value::as_u64)
                .map(|n| n as usize);
            let default = obj
                .get("default")
                .and_then(value_as_display_string)
                .filter(|s| !s.is_empty());
            fields.push(FormField {
                id: id.to_string(),
                label,
                target,
                sources,
                value_type,
                required,
                max_chars,
                default,
            });
        }
    }

    if fields.is_empty() {
        return None;
    }

    Some(FormMapping {
        path: path.to_string(),
        form_id,
        form_version,
        title,
        target_format,
        matcher,
        fields,
        synthesized: false,
    })
}

// ---------------------------------------------------------------------------
// 4. A1 Cell Address & DefinedName Resolution Helpers
// ---------------------------------------------------------------------------

/// Parses a single A1 reference like `"B4"`, `"$AA$3"`, or `"Sheet1!$C$10"` -> `(0-based row, 0-based col)`.
pub fn parse_a1_cell(raw: &str) -> Option<(u32, u32)> {
    let part = raw.trim().trim_start_matches('=');
    let cell_part = match part.rsplit_once('!') {
        Some((_, right)) => right,
        None => part,
    };
    if cell_part.contains(':') {
        return None;
    }
    let clean: String = cell_part.chars().filter(|&c| c != '$').collect();
    let letters_len = clean.chars().take_while(|c| c.is_ascii_alphabetic()).count();
    if letters_len == 0 || letters_len > 3 || letters_len == clean.len() {
        return None;
    }
    let (col_str, row_str) = clean.split_at(letters_len);
    if !row_str.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let row_1based: u32 = row_str.parse().ok()?;
    if row_1based == 0 || row_1based > 1_048_576 {
        return None;
    }
    let mut col_1based: u32 = 0;
    for ch in col_str.bytes() {
        let v = (ch.to_ascii_uppercase() - b'A') as u32 + 1;
        col_1based = col_1based.checked_mul(26)?.checked_add(v)?;
    }
    if col_1based == 0 || col_1based > 16_384 {
        return None;
    }
    Some((row_1based - 1, col_1based - 1))
}

fn defined_name_formula_sheet(formula: &str) -> Option<String> {
    let trimmed = formula.trim().trim_start_matches('=');
    let (sheet_part, _) = trimmed.rsplit_once('!')?;
    let unquoted = sheet_part
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .map(|s| s.replace("''", "'"))
        .unwrap_or_else(|| sheet_part.to_string());
    Some(unquoted)
}

pub(super) fn resolve_defined_name_cell(
    presentation: &Presentation,
    slide: SlideId,
    name: &str,
) -> Option<(u32, u32)> {
    let workbook = presentation.workbook.as_deref()?;
    let local_idx = workbook.sheets.iter().position(|s| s.slide == Some(slide));
    let mut matching = workbook
        .names
        .iter()
        .filter(|dn| !dn.hidden && dn.name.eq_ignore_ascii_case(name));
    let chosen = matching
        .clone()
        .find(|dn| dn.sheet.is_some() && dn.sheet == local_idx)
        .or_else(|| matching.find(|dn| dn.sheet.is_none()))?;
    if let Some(target_sheet) = defined_name_formula_sheet(&chosen.formula)
        && workbook.sheet_index(&target_sheet) != local_idx
    {
        return None;
    }
    parse_a1_cell(&chosen.formula)
}

pub(super) fn sheet_name_for_slide(presentation: &Presentation, slide: SlideId) -> String {
    if let Some(wb) = presentation.workbook.as_deref()
        && let Some(entry) = wb.sheets.iter().find(|s| s.slide == Some(slide))
    {
        return entry.name.clone();
    }
    presentation
        .slide(slide)
        .and_then(|s| s.name.clone())
        .unwrap_or_else(|| "Sheet1".to_string())
}


// ---------------------------------------------------------------------------
// 6. Auto-Synthesize & Draft Heuristic Inference from Active Worksheet
// ---------------------------------------------------------------------------

/// Synthesizes a [`FormMapping`] directly from visible single-cell `DefinedName`s on `slide`.
pub fn synthesize_form_mapping_from_sheet(
    presentation: &Presentation,
    slide: SlideId,
) -> Option<FormMapping> {
    let wb = presentation.workbook.as_deref()?;
    let local_idx = wb.sheets.iter().position(|s| s.slide == Some(slide));
    let sheet_name = sheet_name_for_slide(presentation, slide);
    let mut fields = Vec::new();
    let mut seen_names = BTreeSet::new();

    for dn in &wb.names {
        if dn.hidden || dn.name.starts_with("_xlnm") {
            continue;
        }
        if dn.name.to_ascii_lowercase().starts_with("disclose.") {
            continue;
        }
        if dn.sheet.is_some() && dn.sheet != local_idx {
            continue;
        }
        if resolve_defined_name_cell(presentation, slide, &dn.name).is_none() {
            continue;
        }
        if !seen_names.insert(dn.name.to_ascii_lowercase()) {
            continue;
        }
        let logical = dn
            .name
            .strip_prefix("sd.")
            .or_else(|| dn.name.strip_prefix("claim."))
            .unwrap_or(&dn.name);
        let value_type = if logical.contains("date") {
            FormValueType::Date
        } else {
            FormValueType::Text
        };
        fields.push(FormField {
            id: dn.name.clone(),
            label: logical.to_string(),
            target: FormTarget::DefinedName(dn.name.clone()),
            sources: vec![FormSourceRef::Any(logical.to_string())],
            value_type,
            required: false,
            max_chars: None,
            default: None,
        });
    }

    if fields.is_empty() {
        return None;
    }

    Some(FormMapping {
        path: format!("(sheet:{sheet_name})"),
        form_id: slugify_id(&sheet_name),
        form_version: None,
        title: format!("{sheet_name}（名前付きセル自動検出）"),
        target_format: "xlsx".to_string(),
        matcher: FormMatch {
            template_sha256: None,
            sheet: Some(sheet_name),
            anchors: Vec::new(),
        },
        fields,
        synthesized: true,
    })
}

pub(super) const HEURISTIC_LABEL_RULES: &[(&[&str], &str, &str, FormValueType)] = &[
    (&["適格請求書", "登録番号", "インボイス"], "organization.invoice_number", "登録番号", FormValueType::Text),
    (&["法人番号"], "organization.corporate_number", "法人番号", FormValueType::Text),
    (&["会社名", "法人名", "事業所名", "商号", "団体名", "company"], "organization.name", "会社名", FormValueType::Text),
    (&["代表者", "代表取締役"], "organization.representative", "代表者", FormValueType::Text),
    (&["フリガナ", "ふりがな", "カナ"], "person.name_kana", "ふりがな", FormValueType::Text),
    (&["氏名", "お名前", "申請者名", "担当者", "full name"], "person.full_name", "氏名", FormValueType::Text),
    (&["生年月日", "birthdate", "birth date"], "person.birthdate", "生年月日", FormValueType::Date),
    (&["郵便番号", "〒", "postal"], "address.postal_code", "郵便番号", FormValueType::Text),
    (&["住所", "所在地", "address"], "address.full", "住所", FormValueType::Text),
    (&["電話番号", "連絡先", "tel", "phone"], "contact.phone", "電話番号", FormValueType::Text),
    (&["メール", "email", "e-mail", "mail"], "contact.email", "メールアドレス", FormValueType::Text),
    (&["銀行名", "金融機関", "振込先銀行"], "bank.name", "銀行名", FormValueType::Text),
    (&["支店名", "支店"], "bank.branch", "支店名", FormValueType::Text),
    (&["口座番号"], "bank.account_number", "口座番号", FormValueType::Text),
    (&["申請日", "請求日", "作成日", "提出日", "発行日"], "document.date", "日付", FormValueType::Date),
];

pub(crate) fn inferred_form_field_label(id: &str) -> Option<&'static str> {
    HEURISTIC_LABEL_RULES
        .iter()
        .find(|(_, field_id, _, _)| *field_id == id)
        .map(|(_, _, label, _)| *label)
}

fn slugify_id(input: &str) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch == ' ') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    if out.is_empty() {
        "sheet-form".to_string()
    } else {
        out.trim_end_matches('-').to_string()
    }
}

/// Scans an unlabeled worksheet for common form labels and adjacent input cells (including merged anchors),
/// returning a live draft [`FormMapping`] plus ready-to-save OKF `type: form-mapping` Markdown text.
pub fn infer_draft_form_mapping_from_sheet(
    presentation: &Presentation,
    slide: SlideId,
) -> Option<(FormMapping, String)> {
    let selected = presentation.slide(slide)?;
    let sheet = sheet_of_slide(selected)?;
    let sheet_name = sheet_name_for_slide(presentation, slide);

    let mut fields = Vec::new();
    let mut anchors = Vec::new();
    let mut used_cells = BTreeSet::new();
    let mut used_ids = BTreeSet::new();

    // Sort cells top-to-bottom, left-to-right for deterministic mapping generation.
    let mut cells: Vec<(u32, u32, &str)> = sheet
        .cells
        .iter()
        .filter(|c| !c.text.trim().is_empty() && c.formula.is_none())
        .map(|c| (c.row, c.column, c.text.trim()))
        .collect();
    cells.sort_by_key(|&(r, c, _)| (r, c));

    for (row, col, label_text) in cells {
        if label_text.chars().count() > 28 {
            continue;
        }
        let lower = label_text.to_ascii_lowercase();
        let matched = HEURISTIC_LABEL_RULES.iter().find(|(patterns, _, _, _)| {
            patterns
                .iter()
                .any(|pat| label_text.contains(pat) || lower.contains(pat))
        });
        let Some((_, field_id, _, value_type)) = matched else {
            continue;
        };
        if used_ids.contains(*field_id) {
            continue;
        }

        // Skip past the label cell's own merged span to find the immediate right-hand input cell.
        let label_end_col = sheet
            .merge_at(row, col)
            .map_or(col, |range| range.last_column);
        let cand_col = label_end_col + 1;
        if cand_col >= 64 {
            continue;
        }
        let (target_row, target_col) = match sheet.merge_at(row, cand_col) {
            Some(range) => (range.first_row, range.first_column),
            None => (row, cand_col),
        };
        if !used_cells.insert((target_row, target_col)) {
            continue;
        }
        // Skip if target cell has a formula or looks like another header label
        if let Some(existing) = sheet.cell(target_row, target_col)
            && existing.formula.is_some()
        {
            continue;
        }

        used_ids.insert((*field_id).to_string());
        let addr = cell_name(target_col, target_row);
        if anchors.len() < 3 {
            anchors.push(FormAnchor {
                cell: cell_name(col, row),
                contains: label_text.to_string(),
            });
        }
        let default = if *field_id == "document.date" {
            Some("today".to_string())
        } else {
            None
        };
        let sources = if *field_id == "document.date" {
            Vec::new()
        } else {
            vec![FormSourceRef::Any((*field_id).to_string())]
        };
        fields.push(FormField {
            id: (*field_id).to_string(),
            label: label_text.to_string(),
            target: FormTarget::Cell(addr),
            sources,
            value_type: *value_type,
            required: false,
            max_chars: None,
            default,
        });
    }

    if fields.is_empty() {
        return None;
    }

    let form_id = slugify_id(&sheet_name);
    let path = format!("forms/{form_id}.form-map.md");
    let mapping = FormMapping {
        path: path.clone(),
        form_id: form_id.clone(),
        form_version: Some("1".to_string()),
        title: format!("{sheet_name} フォーム対応表"),
        target_format: "xlsx".to_string(),
        matcher: FormMatch {
            template_sha256: None,
            sheet: Some(sheet_name.clone()),
            anchors: anchors.clone(),
        },
        fields: fields.clone(),
        synthesized: false,
    };

    let markdown = render_form_mapping_markdown(&mapping);
    Some((mapping, markdown))
}

/// Serializes a [`FormMapping`] as an editable OKF `type: form-mapping` Markdown document.
pub fn render_form_mapping_markdown(mapping: &FormMapping) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str("type: form-mapping\n");
    out.push_str(&format!("title: {}\n", yaml_quote(&mapping.title)));
    out.push_str("tags: [form-mapping]\n");
    out.push_str("x-sorane-form-mapping:\n");
    out.push_str("  version: 1\n");
    out.push_str(&format!("  form_id: {}\n", yaml_quote(&mapping.form_id)));
    if let Some(ver) = &mapping.form_version {
        out.push_str(&format!("  form_version: {}\n", yaml_quote(ver)));
    }
    out.push_str(&format!("  format: {}\n", mapping.target_format));
    out.push_str("  match:\n");
    if let Some(sha) = &mapping.matcher.template_sha256 {
        out.push_str(&format!("    template_sha256: {}\n", yaml_quote(sha)));
    }
    if let Some(sheet) = &mapping.matcher.sheet {
        out.push_str(&format!("    sheet: {}\n", yaml_quote(sheet)));
    }
    if !mapping.matcher.anchors.is_empty() {
        out.push_str("    anchors:\n");
        for a in &mapping.matcher.anchors {
            out.push_str(&format!(
                "      - cell: {}\n        contains: {}\n",
                a.cell,
                yaml_quote(&a.contains)
            ));
        }
    }
    out.push_str("  fields:\n");
    for f in &mapping.fields {
        out.push_str(&format!("    - id: {}\n", f.id));
        out.push_str(&format!("      label: {}\n", yaml_quote(&f.label)));
        match &f.target {
            FormTarget::Cell(c) => out.push_str(&format!("      target: {{ cell: {c} }}\n")),
            FormTarget::DefinedName(n) => {
                out.push_str(&format!("      target: {{ name: {} }}\n", yaml_quote(n)));
            }
            FormTarget::SplitDateYmd { year, month, day } => {
                out.push_str(&format!(
                    "      target:\n        split_date_ymd: {{ year: {year}, month: {month}, day: {day} }}\n"
                ));
            }
            FormTarget::SplitDateEra {
                era,
                year,
                month,
                day,
            } => {
                let era_kv = era
                    .as_ref()
                    .map(|e| format!("era: {e}, "))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "      target:\n        split_date_era: {{ {era_kv}year: {year}, month: {month}, day: {day} }}\n"
                ));
            }
            FormTarget::RadioMark {
                checked,
                unchecked,
                options,
            } => {
                out.push_str("      target:\n        radio_mark:\n");
                out.push_str(&format!("          checked: {}\n", yaml_quote(checked)));
                out.push_str(&format!("          unchecked: {}\n", yaml_quote(unchecked)));
                out.push_str("          options:\n");
                for (k, cell) in options {
                    out.push_str(&format!("            {k}: {cell}\n"));
                }
            }
            FormTarget::SplitDigits { cells, lengths } => {
                let cells_str = cells.join(", ");
                let lens_str: Vec<String> = lengths.iter().map(|n| n.to_string()).collect();
                out.push_str(&format!(
                    "      target:\n        split_digits: {{ cells: [{cells_str}], lengths: [{}] }}\n",
                    lens_str.join(", ")
                ));
            }
        }
        if !f.sources.is_empty() {
            out.push_str("      sources:\n");
            for s in &f.sources {
                match s {
                    FormSourceRef::Profile(k) => out.push_str(&format!("        - profile: {k}\n")),
                    FormSourceRef::Credential(k) => {
                        out.push_str(&format!("        - credential: {k}\n"))
                    }
                    FormSourceRef::Any(k) => out.push_str(&format!("        - any: {k}\n")),
                }
            }
        }
        let vt = match f.value_type {
            FormValueType::Text => "text",
            FormValueType::Date => "date",
            FormValueType::DateJa => "date_ja",
            FormValueType::Integer => "integer",
            FormValueType::Bool => "bool",
            FormValueType::Enum => "enum",
        };
        out.push_str(&format!("      value_type: {vt}\n"));
        if let Some(def) = &f.default {
            out.push_str(&format!("      default: {}\n", yaml_quote(def)));
        }
    }
    out.push_str("---\n\n");
    out.push_str(&format!("# {}\n\n", mapping.title));
    out.push_str("シートの見出しから自動生成されたフォーム対応表ドラフトです。必要に応じてセル番地や `sources` を調整してください。\n");
    out
}

pub(super) fn yaml_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

