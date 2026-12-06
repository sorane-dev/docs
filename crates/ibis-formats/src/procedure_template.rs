// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Authoring drafts for the soraneSend `.procedure.md` interchange format.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ibis_doc_model::{Presentation, SlideId};

use crate::form_assist::{
    FormMapping, FormTarget, FormValueType, infer_draft_form_mapping_from_sheet,
    inferred_form_field_label, synthesize_form_mapping_from_sheet,
};

pub struct ProcedureDraft {
    pub id: String,
    pub filename: String,
    pub markdown: String,
    pub field_count: usize,
}

fn field_id(source: &str, used: &mut BTreeSet<String>) -> String {
    let name: String = source
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let name = name.trim_matches('_');
    let stem = if name.starts_with(|c: char| c.is_ascii_lowercase()) {
        name.to_owned()
    } else if name.is_empty() {
        "field".to_owned()
    } else {
        format!("field_{name}")
    };
    let mut id = stem[..stem.len().min(32)].to_owned();
    let mut index = 2;
    while !used.insert(id.clone()) {
        let suffix = format!("_{index}");
        id = format!("{}{suffix}", &stem[..stem.len().min(32 - suffix.len())]);
        index += 1;
    }
    id
}

/// Derive field definitions for a new procedure. Edit the existing draft to retain its ID on revision.
/// Workbook answers, defaults, and profile values stay in the original workbook.
pub fn draft_from_sheet(
    presentation: &Presentation,
    slide: SlideId,
    mapping: Option<&FormMapping>,
    title: Option<&str>,
) -> Result<ProcedureDraft, String> {
    let sheet = presentation
        .slide(slide)
        .ok_or("選択中のワークシートが見つかりません。")?;
    ibis_doc_model::sheet_calc::sheet_of_slide(sheet).ok_or("ワークシートを選択してください。")?;
    let sheet_name = sheet
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("申請書");
    let synthesized = mapping
        .is_none()
        .then(|| synthesize_form_mapping_from_sheet(presentation, slide))
        .flatten();
    let inferred = if mapping.is_none() && synthesized.is_none() {
        infer_draft_form_mapping_from_sheet(presentation, slide).map(|(mapping, _)| mapping)
    } else {
        None
    };
    let mapping = mapping.or(synthesized.as_ref()).or(inferred.as_ref());
    let fields = mapping
        .map(|mapping| mapping.fields.as_slice())
        .unwrap_or_default();
    let title = title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or(sheet_name);
    let title: String = title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .scan(0, |len, c| {
            *len += c.len_utf16();
            (*len <= 120).then_some(c)
        })
        .collect();
    let mut random_id = [0u8; 16];
    getrandom::fill(&mut random_id)
        .map_err(|_| "申請テンプレートの ID を生成できませんでした。")?;
    let id = format!("procedure-{}", URL_SAFE_NO_PAD.encode(random_id));
    let mut markdown = format!(
        "---\nschema: sorane.procedure.template.v1\n# 改版するときは id を保ち、version を更新してください。\nid: {id}\nversion: \"1.0.0\"\ntitle: {}\n",
        quote(&title)
    );
    if fields.is_empty() {
        markdown.push_str("# 入力欄が見つからない場合は、次の例を参考に追加してください。\n# intake_fields:\n#   - id: applicant_name\n#     label: 申請者氏名\n#     type: text\n#     required: true\nintake_fields: []\n");
    } else {
        markdown.push_str(concat!(
            "# 原本と照合し、申請者が記入する項目だけを残してください。\n",
            "# 下記は選択中のシートから拾った候補です。抜けている項目や必須条件を補ってください。\n",
            "intake_fields:\n",
        ));
    }
    let mut used = BTreeSet::new();
    for field in fields {
        let label = if inferred.is_some() {
            inferred_form_field_label(&field.id).unwrap_or(&field.label)
        } else {
            &field.label
        };
        let label: String = label
            .chars()
            .scan(0, |len, c| {
                *len += c.len_utf16();
                (*len <= 64).then_some(c)
            })
            .collect();
        let (kind, options) = match (&field.value_type, &field.target) {
            (FormValueType::Date | FormValueType::DateJa, _) => ("date", None),
            (FormValueType::Integer, _) => ("number", None),
            (FormValueType::Bool, _) => ("boolean", None),
            (FormValueType::Enum, FormTarget::RadioMark { options, .. }) if !options.is_empty() => {
                ("select", Some(options))
            }
            _ => ("text", None),
        };
        if let FormTarget::Cell(cell) | FormTarget::DefinedName(cell) = &field.target {
            let _ = writeln!(markdown, "  # 原本 {}", quote(cell));
        }
        let _ = writeln!(
            markdown,
            "  - id: {}\n    label: {}\n    type: {kind}\n    required: {}",
            field_id(&field.id, &mut used),
            quote(&label),
            field.required
        );
        if let Some(options) = options {
            markdown.push_str("    options:\n");
            for option in options.keys() {
                let _ = writeln!(markdown, "      - {}", quote(option));
            }
        }
    }
    markdown.push_str("review_fields: []\nworkflow:\n  initial_status: pending\n---\n\n## 申請案内\n\n<!-- 対象者、申請手順、添付書類、問い合わせ先を確認して記入してください。 -->\n");
    Ok(ProcedureDraft {
        filename: format!("{id}.procedure.md"),
        id,
        markdown,
        field_count: fields.len(),
    })
}

fn quote(value: &str) -> String {
    serde_json::Value::String(value.to_owned()).to_string()
}
