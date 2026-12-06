// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Additional conditions for one view of a finite worksheet table.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Conditions {
    #[serde(default)]
    pub filters: Vec<Filter>,
    #[serde(default)]
    pub measure: Measure,
    #[serde(default)]
    pub reference: Option<Reference>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub column: String,
    /// Multiple values are ORed within this single column.
    pub values: Vec<Value>,
}

/// The current numeric column is the numerator. With a denominator set,
/// divide the two sums over the same eligible rows, then scale the result.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Measure {
    pub denominator: Option<String>,
    pub scale: f64,
    pub unit: String,
    /// The source definition requires these columns to have one fixed value.
    pub fixed_columns: Vec<String>,
}

impl Default for Measure {
    fn default() -> Self {
        Self {
            denominator: None,
            scale: 1.0,
            unit: String::new(),
            fixed_columns: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub label: String,
    #[serde(default)]
    pub filters: Vec<Filter>,
    pub minimum_entities: usize,
}

fn filter_schema() -> Value {
    json!({"type":"array","maxItems":16,"items":{
        "type":"object","properties":{
            "column":{"type":"string"},
            "values":{"type":"array","minItems":1,"maxItems":100,
                "items":{"type":["string","number","boolean","null"]}}
        },"required":["column","values"],"additionalProperties":false
    }})
}

/// Common input schema for the GUI Assistant and its live MCP transport.
pub fn preview_properties() -> Value {
    json!({
        "context_id":{"type":"string","description":"Current comparison context ID"},
        "baseline":{"type":["string","number","boolean"],"description":"A pinned entity key"},
        "metric":{"type":"string","description":"Numeric table column used as the measure or ratio numerator"},
        "breakdown":{"type":["string","null"],"description":"A table column, or null to remove the breakdown"},
        "filters": filter_schema(),
        "measure":{"type":"object","additionalProperties":false,"properties":{
            "denominator":{"type":["string","null"],"description":"Column of a positive ratio denominator, or null for a sum"},
            "scale":{"type":"number","exclusiveMinimum":0},
            "unit":{"type":"string","maxLength":64},
            "fixed_columns":{"type":"array","maxItems":16,"items":{"type":"string"},
                "description":"Columns that must each be fixed to a single non-null filter value for this measure"}
        }},
        "reference":{"type":["object","null"],"additionalProperties":false,"properties":{
            "label":{"type":"string","minLength":1,"maxLength":128},
            "filters":filter_schema(),
            "minimum_entities":{"type":"integer","minimum":1,"maximum":100000}
        },"required":["label","minimum_entities"],"description":"Median across eligible unpinned entities using the same measure and base filters"}
    })
}

pub const PREVIEW_DESCRIPTION: &str = "Preview a pinned table comparison against the supplied context_id. Use get_workbook_context or assistant_analysis_context first. The candidate is shown in Data > Show Comparison. It does not change the workbook or apply the candidate.";

/// A portable local copy of the applied view. The query is provenance only.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub version: u32,
    pub source: RecipeSource,
    pub entity: String,
    pub metric: String,
    pub breakdown: Option<String>,
    pub pins: Vec<Value>,
    pub conditions: Conditions,
}

pub const RECIPE_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeSource {
    pub sheet: String,
    pub table: String,
    pub data_sha256: String,
    pub query: Option<Value>,
}

/// Hash the table's ordered values rather than the workbook's path, styles,
/// formulas, or container metadata. Relative cell addresses survive moves.
pub fn table_data_sha256(
    sheet: &crate::Sheet,
    table: &crate::SheetTable,
    rows: Option<(u32, u32)>,
) -> String {
    use crate::CellValue;
    use sha2::{Digest, Sha256};

    fn add_text(hash: &mut Sha256, text: &str) {
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text.as_bytes());
    }

    let mut hash = Sha256::new();
    hash.update(b"comparison-table-v1");
    hash.update((table.columns.len() as u64).to_le_bytes());
    for column in &table.columns {
        add_text(&mut hash, column);
    }
    if let Some((first, last)) = rows {
        hash.update((u64::from(last) - u64::from(first) + 1).to_le_bytes());
        for cell in sheet.cells_in_rows(first, last).iter().filter(|cell| {
            (table.range.first_column..=table.range.last_column).contains(&cell.column)
                && !cell.value.is_empty()
        }) {
            hash.update((cell.row - first).to_le_bytes());
            hash.update((cell.column - table.range.first_column).to_le_bytes());
            match &cell.value {
                CellValue::Number(value) => {
                    hash.update([1]);
                    hash.update(value.to_bits().to_le_bytes());
                }
                CellValue::Text(value) => {
                    hash.update([2]);
                    add_text(&mut hash, value);
                }
                CellValue::Bool(value) => hash.update([3, u8::from(*value)]),
                CellValue::Error(value) => {
                    hash.update([4]);
                    add_text(&mut hash, value.as_str());
                }
                CellValue::Empty => unreachable!("empty cells are omitted"),
            }
        }
    } else {
        hash.update(0u64.to_le_bytes());
    }
    format!("{:x}", hash.finalize())
}
