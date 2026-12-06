// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ibis_doc_model::comparison_view::{Conditions, Filter, Measure, Reference};
use ibis_doc_model::{CellRange, CellValue, Sheet, SheetTable, SlideId};
use serde_json::{Value, json};

use crate::ext::*;
use crate::shell::chrome::{Dropdown, DropdownItem, SidebarPanel, action_button, dropdown_row};
use crate::shell::editor::{BaseEditor, sheet_of};
use crate::shell::i18n::{format, text};

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[path = "table_compare_recipe.rs"]
pub(crate) mod recipe;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use recipe::ComparisonRecipeExtCrate as _;

const MAX_PINS: usize = 3;
const DETAIL_PAGE_SIZE: usize = 12;
static NEXT_COMPARISON: AtomicU64 = AtomicU64::new(1);

pub(crate) struct TableComparison {
    slide: SlideId,
    table: String,
    entity: String,
    metric: String,
    breakdown: Option<String>,
    pins: Vec<CellValue>,
    page: usize,
    result: RefCell<Option<(CacheKey, Comparison)>>,
    identity: u64,
    revision: u64,
    preview: Option<ComparisonPreview>,
    conditions: Conditions,
}

struct ComparisonPreview {
    context: String,
    candidate: Box<TableComparison>,
    membership: Value,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Columns {
    entity: u32,
    metric: u32,
    breakdown: Option<u32>,
}

#[derive(PartialEq, Eq)]
struct CacheKey {
    cells: usize,
    layout: u64,
    columns: Columns,
}

#[derive(Clone, Copy)]
enum Field {
    Entity,
    Metric,
    Breakdown,
}

impl TableComparison {
    fn new(slide: SlideId, table: &SheetTable, metric: String) -> Self {
        Self {
            slide,
            table: table.name.clone(),
            entity: table.columns[0].clone(),
            metric,
            breakdown: None,
            pins: Vec::new(),
            page: 0,
            result: RefCell::new(None),
            identity: NEXT_COMPARISON.fetch_add(1, Ordering::Relaxed),
            revision: 0,
            preview: None,
            conditions: Conditions::default(),
        }
    }

    fn reset_result(&mut self) {
        self.page = 0;
        self.result.get_mut().take();
        self.revision = self.revision.wrapping_add(1);
        self.preview = None;
    }

    fn columns(&self, table: &SheetTable) -> Option<Columns> {
        let find = |name: &str| column_index(table, name);
        Some(Columns {
            entity: find(&self.entity)?,
            metric: find(&self.metric)?,
            breakdown: match &self.breakdown {
                Some(name) => Some(find(name)?),
                None => None,
            },
        })
    }

    fn compile(&self, table: &SheetTable) -> Option<CompiledConditions> {
        let measure = &self.conditions.measure;
        let filters = compile_filters(table, &self.conditions.filters)?;
        if !measure.scale.is_finite()
            || measure.scale <= 0.0
            || measure.unit.len() > 64
            || measure.fixed_columns.len() > 16
            || measure.fixed_columns.iter().any(|column| {
                !self.conditions.filters.iter().any(|filter| {
                    &filter.column == column
                        && filter.values.len() == 1
                        && !filter.values[0].is_null()
                })
            })
        {
            return None;
        }
        let denominator = match &measure.denominator {
            Some(name) if name != &self.metric && name != &self.entity => {
                Some(column_index(table, name)?)
            }
            Some(_) => return None,
            None => None,
        };
        let reference = match &self.conditions.reference {
            Some(reference)
                if !reference.label.trim().is_empty()
                    && reference.label.len() <= 128
                    && (1..=100_000).contains(&reference.minimum_entities) =>
            {
                Some(compile_filters(table, &reference.filters)?)
            }
            Some(_) => return None,
            None => None,
        };
        Some(CompiledConditions {
            filters,
            denominator,
            scale: measure.scale,
            reference,
        })
    }

    fn context_id(&self, file: u64, sheet: &Sheet, table: &SheetTable) -> String {
        format!(
            "{file}:{}:{}:{}:{}",
            self.identity,
            self.revision,
            sheet.cells.content_id(),
            table_layout(table)
        )
    }

    fn result<'a>(
        &'a self,
        sheet: &Sheet,
        table: &SheetTable,
        columns: Columns,
    ) -> Option<std::cell::Ref<'a, Comparison>> {
        let key = CacheKey {
            cells: sheet.cells.content_id(),
            layout: table_layout(table),
            columns,
        };
        if !self
            .result
            .borrow()
            .as_ref()
            .is_some_and(|(cached, _)| *cached == key)
        {
            let conditions = self.compile(table)?;
            *self.result.borrow_mut() =
                Some((key, compare(sheet, table, columns, &self.pins, &conditions)));
        }
        Some(std::cell::Ref::map(self.result.borrow(), |cached| {
            &cached.as_ref().expect("comparison result").1
        }))
    }
}

fn table_layout(table: &SheetTable) -> u64 {
    let mut hash = DefaultHasher::new();
    table.columns.hash(&mut hash);
    table.range.first_column.hash(&mut hash);
    table.range.last_column.hash(&mut hash);
    data_rows(table).hash(&mut hash);
    hash.finish()
}

fn column_index(table: &SheetTable, name: &str) -> Option<u32> {
    let index = table.columns.iter().position(|label| label == name)?;
    table
        .range
        .first_column
        .checked_add(u32::try_from(index).ok()?)
        .filter(|column| *column <= table.range.last_column)
}

struct CompiledConditions {
    filters: Vec<(u32, Vec<Value>)>,
    denominator: Option<u32>,
    scale: f64,
    reference: Option<Vec<(u32, Vec<Value>)>>,
}

fn valid_key(value: &Value) -> bool {
    match value {
        Value::String(value) => value.len() <= 4096,
        Value::Number(value) => value.as_f64().is_some_and(f64::is_finite),
        Value::Bool(_) | Value::Null => true,
        _ => false,
    }
}

fn compile_filters(table: &SheetTable, filters: &[Filter]) -> Option<Vec<(u32, Vec<Value>)>> {
    let mut used = std::collections::BTreeSet::new();
    (filters.len() <= 16).then_some(())?;
    filters
        .iter()
        .map(|filter| {
            let column = column_index(table, &filter.column)?;
            (used.insert(column)
                && (1..=100).contains(&filter.values.len())
                && filter.values.iter().all(valid_key))
            .then(|| (column, filter.values.clone()))
        })
        .collect()
}

fn matches_filters(sheet: &Sheet, row: u32, filters: &[(u32, Vec<Value>)]) -> bool {
    filters.iter().all(|(column, values)| {
        let cell = sheet.cell(row, *column).map(|cell| &cell.value);
        values.iter().any(|value| match (cell, value) {
            (None | Some(CellValue::Empty), Value::Null) => true,
            (Some(CellValue::Text(cell)), Value::String(value)) => cell == value,
            (Some(CellValue::Bool(cell)), Value::Bool(value)) => cell == value,
            (Some(CellValue::Number(cell)), Value::Number(value)) => Some(*cell) == value.as_f64(),
            _ => false,
        })
    })
}

fn data_rows(table: &SheetTable) -> Option<(u32, u32)> {
    let first = table.range.first_row.checked_add(table.header_rows)?;
    let last = table.range.last_row.checked_sub(table.totals_rows)?;
    (first <= last).then_some((first, last))
}

fn dimension(value: &CellValue) -> Option<CellValue> {
    match value {
        CellValue::Text(label) if !label.trim().is_empty() => Some(value.clone()),
        CellValue::Number(n) if n.is_finite() => {
            Some(CellValue::Number(if *n == 0.0 { 0.0 } else { *n }))
        }
        CellValue::Bool(_) => Some(value.clone()),
        _ => None,
    }
}

fn present_label(value: &CellValue) -> String {
    match value {
        CellValue::Text(label) => label.to_owned(),
        CellValue::Number(n) => n.to_string(),
        CellValue::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
        _ => text("xlsx.compare.blank-category").to_string(),
    }
}

fn key_value(value: &CellValue) -> Value {
    match value {
        CellValue::Text(value) => json!(value),
        CellValue::Number(value) => json!(value),
        CellValue::Bool(value) => json!(value),
        _ => Value::Null,
    }
}

fn entity_key(value: &Value) -> Option<CellValue> {
    let key = match value {
        Value::String(value) => CellValue::Text(value.clone()),
        Value::Bool(value) => CellValue::Bool(*value),
        Value::Number(value) => CellValue::Number(value.as_f64()?),
        _ => return None,
    };
    dimension(&key)
}

fn compare_dimensions(a: &CellValue, b: &CellValue) -> std::cmp::Ordering {
    let kind = |key: &CellValue| match key {
        CellValue::Text(_) => 0,
        CellValue::Number(_) => 1,
        CellValue::Bool(_) => 2,
        _ => 3,
    };
    match (a, b) {
        (CellValue::Text(a), CellValue::Text(b)) => a.cmp(b),
        (CellValue::Number(a), CellValue::Number(b)) => a.total_cmp(b),
        (CellValue::Bool(a), CellValue::Bool(b)) => a.cmp(b),
        _ => kind(a).cmp(&kind(b)),
    }
}

#[derive(Clone)]
struct Total {
    sum: f64,
    count: u32,
    skipped: u32,
    first: Option<u32>,
    denominator: Option<f64>,
    scale: f64,
}

impl Total {
    fn new(conditions: &CompiledConditions) -> Self {
        Self {
            sum: 0.0,
            count: 0,
            skipped: 0,
            first: None,
            denominator: conditions.denominator.map(|_| 0.0),
            scale: conditions.scale,
        }
    }

    fn add(&mut self, row: u32, value: Option<f64>, denominator: Option<f64>) {
        self.first.get_or_insert(row);
        let denominator = denominator.filter(|n| n.is_finite() && *n > 0.0);
        if let Some(value) = value.filter(|n| n.is_finite())
            && (self.denominator.is_none() || denominator.is_some())
        {
            self.sum += value;
            if let Some((sum, value)) = self.denominator.as_mut().zip(denominator) {
                *sum += value;
            }
            self.count += 1;
        } else {
            self.skipped += 1;
        }
    }

    fn value(&self) -> Option<f64> {
        if self
            .denominator
            .is_some_and(|denominator| !denominator.is_finite() || denominator <= 0.0)
        {
            return None;
        }
        let value = (self.sum / self.denominator.unwrap_or(1.0)) * self.scale;
        (self.count > 0 && value.is_finite()).then_some(value)
    }

    // With a known total, an absent category contributes zero. A category
    // with source rows but no valid metric has no known value.
    fn contribution(&self, total: &Self) -> Option<f64> {
        if self.first.is_none() && self.denominator.is_none() && total.value().is_some() {
            return Some(0.0);
        }
        self.value()
    }
}

struct Comparison {
    totals: Vec<Total>,
    details: Vec<(CellValue, Vec<Total>)>,
    reference: Vec<(CellValue, f64)>,
}

impl Comparison {
    fn quartiles(&self, minimum: usize) -> Option<[f64; 2]> {
        let last = self.reference.len().checked_sub(1)?;
        (self.reference.len() >= minimum).then(|| {
            let quantile = |numerator: usize| {
                let rank = numerator * last;
                let i = rank / 4;
                let fraction = (rank % 4) as f64 / 4.0;
                self.reference[i].1 * (1.0 - fraction)
                    + self.reference[(i + 1).min(last)].1 * fraction
            };
            [quantile(1), quantile(3)]
        })
    }

    fn median(&self, minimum: usize) -> Option<f64> {
        let n = self.reference.len();
        if n < minimum || n == 0 {
            return None;
        }
        let right = self.reference[n / 2].1;
        Some(if n % 2 == 0 {
            self.reference[n / 2 - 1].1 / 2.0 + right / 2.0
        } else {
            right
        })
    }
}

fn difference(base: Option<f64>, value: Option<f64>) -> Option<f64> {
    let difference = value? - base?;
    difference.is_finite().then_some(difference)
}

fn reference_changes(base: &Comparison, candidate: &Comparison) -> Value {
    let base = base
        .reference
        .iter()
        .map(|(key, _)| key)
        .collect::<std::collections::HashSet<_>>();
    let candidate = candidate
        .reference
        .iter()
        .map(|(key, _)| key)
        .collect::<std::collections::HashSet<_>>();
    let sample = |keys: &std::collections::HashSet<&CellValue>,
                  other: &std::collections::HashSet<&CellValue>| {
        let mut changed = keys.difference(other).copied().collect::<Vec<_>>();
        changed.sort_by(|a, b| compare_dimensions(a, b));
        json!({"count":changed.len(),"sample":changed.into_iter().take(DETAIL_PAGE_SIZE).map(key_value).collect::<Vec<_>>()})
    };
    json!({"retained":base.intersection(&candidate).count(),"added":sample(&candidate,&base),"removed":sample(&base,&candidate)})
}

fn reference_label(reference: &Reference, comparison: &Comparison) -> impl IntoElement {
    let quartiles = comparison.quartiles(reference.minimum_entities);
    v_flex()
        .gap_1()
        .text_sm()
        .child(format(
            "xlsx.compare.reference",
            &[
                ("label", &reference.label),
                ("count", &comparison.reference.len()),
                ("minimum", &reference.minimum_entities),
                (
                    "median",
                    &display_number(comparison.median(reference.minimum_entities), false),
                ),
            ],
        ))
        .when_some(quartiles, |div, [q1, q3]| {
            div.child(format(
                "xlsx.compare.quartiles",
                &[
                    ("q1", &display_number(Some(q1), false)),
                    ("q3", &display_number(Some(q3), false)),
                ],
            ))
        })
        .when(!reference.filters.is_empty(), |div| {
            div.child(display_filters(&reference.filters))
        })
}

fn display_filters(filters: &[Filter]) -> String {
    filters
        .iter()
        .map(|filter| {
            let values = filter
                .values
                .iter()
                .take(4)
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| value.to_string())
                })
                .collect::<Vec<_>>()
                .join(", ");
            let remaining = filter.values.len().saturating_sub(4);
            if remaining == 0 {
                format!("{} = {values}", filter.column)
            } else {
                format!("{} = {values} +{remaining}", filter.column)
            }
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn difference_rate(base: Option<f64>, delta: Option<f64>) -> Option<f64> {
    let base = base?;
    if base == 0.0 {
        return None;
    }
    let rate = (delta? / base.abs()) * 100.0;
    rate.is_finite().then_some(rate)
}

fn compare(
    sheet: &Sheet,
    table: &SheetTable,
    columns: Columns,
    pins: &[CellValue],
    conditions: &CompiledConditions,
) -> Comparison {
    let blank = Total::new(conditions);
    let mut totals = vec![blank.clone(); pins.len()];
    let mut details = HashMap::<CellValue, Vec<Total>>::new();
    let mut reference = HashMap::<CellValue, Total>::new();
    if let Some((first, last)) = data_rows(table) {
        for entity in sheet
            .cells_in_rows(first, last)
            .iter()
            .filter(|cell| cell.column == columns.entity)
        {
            let index = pins.iter().position(|pin| match (&entity.value, pin) {
                (CellValue::Number(a), CellValue::Number(b)) => a == b,
                (a, b) => a == b,
            });
            if index.is_none() && conditions.reference.is_none() {
                continue;
            }
            let row = entity.row;
            if !matches_filters(sheet, row, &conditions.filters) {
                continue;
            }
            let value = sheet
                .cell(row, columns.metric)
                .and_then(|cell| cell.value.as_number());
            let denominator = conditions
                .denominator
                .and_then(|col| sheet.cell(row, col))
                .and_then(|cell| cell.value.as_number());
            let Some(index) = index else {
                if let Some(filters) = &conditions.reference
                    && matches_filters(sheet, row, filters)
                    && let Some(key) = dimension(&entity.value)
                {
                    reference.entry(key).or_insert_with(|| blank.clone()).add(
                        row,
                        value,
                        denominator,
                    );
                }
                continue;
            };
            totals[index].add(row, value, denominator);
            if let Some(column) = columns.breakdown {
                let category = sheet
                    .cell(row, column)
                    .and_then(|cell| dimension(&cell.value))
                    .unwrap_or_default();
                let entries = details
                    .entry(category)
                    .or_insert_with(|| vec![blank.clone(); pins.len()]);
                entries[index].add(row, value, denominator);
            }
        }
    }
    let magnitude = |values: &[Total]| -> f64 {
        let value = |i: usize| values[i].contribution(&totals[i]);
        (1..values.len())
            .filter_map(|i| difference(value(0), value(i)))
            .map(f64::abs)
            .fold(0., f64::max)
    };
    let mut details = details
        .into_iter()
        .map(|(key, values)| {
            let magnitude = magnitude(&values);
            (key, values, magnitude)
        })
        .collect::<Vec<_>>();
    details.sort_by(|(a, _, a_magnitude), (b, _, b_magnitude)| {
        b_magnitude
            .total_cmp(a_magnitude)
            .then_with(|| compare_dimensions(a, b))
    });
    let mut reference = reference
        .into_iter()
        .filter_map(|(key, total)| Some((key, total.value()?)))
        .collect::<Vec<_>>();
    reference.sort_by(|(a, x), (b, y)| x.total_cmp(y).then_with(|| compare_dimensions(a, b)));
    Comparison {
        totals,
        details: details
            .into_iter()
            .map(|(key, values, _)| (key, values))
            .collect(),
        reference,
    }
}

fn display_number(value: Option<f64>, signed: bool) -> String {
    let Some(value) = value.filter(|value| value.is_finite()) else {
        return "—".into();
    };
    if value == 0.0 {
        return "0".into();
    }
    let magnitude = value.abs();
    let digits = if (0.00001..1e9).contains(&magnitude) {
        format!("{magnitude:.5}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    } else {
        format!("{magnitude:.5e}")
    };
    match value.is_sign_negative() {
        true => format!("−{digits}"),
        false if signed => format!("+{digits}"),
        false => digits,
    }
}

#[ibis_office_macros::editor_ext(TableComparisonExt)]
impl BaseEditor {
    pub(crate) fn table_comparison_context(&self) -> Option<Value> {
        let panel = self.sheet_state()?.panels.table_comparison.as_ref()?;
        let slide = self.presentation().slide(panel.slide)?;
        let (_, sheet) = sheet_of(slide)?;
        let table = sheet
            .tables
            .iter()
            .find(|table| table.name == panel.table)?;
        let columns = panel.columns(table)?;
        let context = panel.context_id(self.file_id, sheet, table);
        let report = |panel: &TableComparison, columns: Columns| {
            let result = panel.result(sheet, table, columns)?;
            let total = |total: &Total| {
                json!({
                    "value": total.value(), "numeric_rows": total.count, "excluded_rows": total.skipped,
                    "source_cell":total.first.map(|row| ibis_doc_model::cell_name(columns.metric, row)),
                    "denominator_total":total.denominator.filter(|value| value.is_finite()),
                })
            };
            let reference = panel.conditions.reference.as_ref().map(|reference| {
                json!({
                    "label":reference.label,"filters":reference.filters,
                    "entities":result.reference.len(),"minimum_entities":reference.minimum_entities,
                    "median":result.median(reference.minimum_entities),
                    "quartiles":result.quartiles(reference.minimum_entities),
                })
            });
            let baseline = result.totals.first().and_then(Total::value);
            let targets = panel
                .pins
                .iter()
                .zip(&result.totals)
                .map(|(entity, value)| {
                    let mut entry = total(value);
                    entry["key"] = key_value(entity);
                    let delta = difference(baseline, value.value());
                    entry["difference"] = json!(delta);
                    entry["difference_percent"] = json!(difference_rate(baseline, delta));
                    if let Some(reference) = &reference {
                        entry["difference_from_reference"] =
                            json!(difference(reference["median"].as_f64(), value.value()));
                    }
                    entry
                })
                .collect::<Vec<_>>();
            let breakdown = result
                .details
                .iter()
                .take(DETAIL_PAGE_SIZE)
                .map(|(key, details)| {
                    let values = details
                        .iter()
                        .zip(&result.totals)
                        .map(|(detail, overall)| {
                            let mut entry = total(detail);
                            entry["value"] = json!(detail.contribution(overall));
                            entry
                        })
                        .collect::<Vec<_>>();
                    json!({"key":key_value(key),"values":values})
                })
                .collect::<Vec<_>>();
            Some(
                json!({"targets":targets,"baseline":panel.pins.first().map(key_value),
                "measure":panel.metric,"definition":panel.conditions.measure,"filters":panel.conditions.filters,
                "aggregation":if panel.conditions.measure.denominator.is_some() {"ratio_of_sums"} else {"sum"},
                "reference":reference,"breakdown_column":panel.breakdown,
                "breakdown":breakdown,"breakdown_total":result.details.len()}),
            )
        };
        let selection = self
            .comparison_source_cell()
            .and_then(|(source, col, row)| {
                (source == panel.slide
                    && (table.range.first_column..=table.range.last_column).contains(&col)
                    && data_rows(table).is_some_and(|(first, last)| (first..=last).contains(&row)))
                .then(|| sheet.cell(row, columns.entity))
                .flatten()
                .and_then(|cell| dimension(&cell.value))
            });
        let candidate = panel
            .preview
            .as_ref()
            .filter(|preview| preview.context == context)
            .and_then(|preview| {
                let columns = preview.candidate.columns(table)?;
                let mut data = report(&preview.candidate, columns)?;
                data["reference_membership"] = preview.membership.clone();
                Some(data)
            });
        Some(
            json!({"context_id":context,"sheet":slide.name,"table":table.name,"entity_column":panel.entity,
            "columns":table.columns,"selected_key":selection.as_ref().map(key_value),
            "scope":"entire_table_with_explicit_filters","applied":report(panel, columns),"candidate":candidate}),
        )
    }

    pub(crate) fn preview_table_comparison(
        &mut self,
        request: &Value,
        cx: &mut Context<Self>,
    ) -> Value {
        let Some(args) = request.as_object().filter(|args| {
            args.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "context_id"
                        | "baseline"
                        | "metric"
                        | "breakdown"
                        | "filters"
                        | "measure"
                        | "reference"
                )
            })
        }) else {
            return json!({"error":"Unexpected table comparison arguments"});
        };
        let Some(panel) = self
            .sheet_state()
            .and_then(|s| s.panels.table_comparison.as_ref())
            .filter(|panel| !panel.pins.is_empty())
        else {
            return json!({"error":"Open Data Comparison and pin the entities first"});
        };
        let Some((_, sheet)) = self.presentation().slide(panel.slide).and_then(sheet_of) else {
            return json!({"state":"stale"});
        };
        let Some(table) = sheet.tables.iter().find(|table| table.name == panel.table) else {
            return json!({"state":"stale"});
        };
        let context = panel.context_id(self.file_id, sheet, table);
        if request["context_id"].as_str() != Some(context.as_str()) {
            return json!({"state":"stale","error":"Read the latest table comparison before previewing"});
        }
        let mut candidate = TableComparison::new(panel.slide, table, panel.metric.clone());
        candidate.entity.clone_from(&panel.entity);
        candidate.pins.clone_from(&panel.pins);
        candidate.breakdown.clone_from(&panel.breakdown);
        candidate.conditions.clone_from(&panel.conditions);
        if let Some(baseline) = args.get("baseline") {
            let Some(index) = entity_key(baseline)
                .and_then(|key| candidate.pins.iter().position(|pin| *pin == key))
            else {
                return json!({"error":"The baseline must be a pinned entity key"});
            };
            let key = candidate.pins.remove(index);
            candidate.pins.insert(0, key);
        }
        if let Some(metric) = args.get("metric") {
            let Some(metric) = metric.as_str().filter(|name| *name != candidate.entity) else {
                return json!({"error":"Choose a measure different from the entity column"});
            };
            if metric != candidate.metric {
                candidate.metric = metric.to_owned();
                candidate.conditions.measure = Measure::default();
                if candidate.breakdown.as_deref() == Some(metric) {
                    candidate.breakdown = None;
                }
            }
        }
        if let Some(breakdown) = args.get("breakdown") {
            candidate.breakdown = if breakdown.is_null() {
                None
            } else {
                let Some(column) = breakdown
                    .as_str()
                    .filter(|name| *name != candidate.entity && *name != candidate.metric)
                else {
                    return json!({"error":"Choose a breakdown column different from the entity and measure"});
                };
                Some(column.to_owned())
            };
        }
        if let Some(value) = args.get("filters") {
            let Ok(filters) = serde_json::from_value::<Vec<Filter>>(value.clone()) else {
                return json!({"error":"Invalid comparison filters"});
            };
            candidate.conditions.filters = filters;
        }
        if let Some(value) = args.get("measure") {
            let Ok(measure) = serde_json::from_value::<Measure>(value.clone()) else {
                return json!({"error":"Invalid measure definition"});
            };
            candidate.conditions.measure = measure;
        }
        if let Some(value) = args.get("reference") {
            let Ok(reference) = serde_json::from_value::<Option<Reference>>(value.clone()) else {
                return json!({"error":"Invalid comparison reference"});
            };
            candidate.conditions.reference = reference;
        }
        let Some(columns) = candidate.columns(table) else {
            return json!({"error":"A requested column is unavailable"});
        };
        let membership = {
            let Some(result) = candidate.result(sheet, table, columns) else {
                return json!({"error":"Check the filter columns and values, denominator, scale, and required single-value filters"});
            };
            panel
                .columns(table)
                .and_then(|columns| panel.result(sheet, table, columns))
                .map(|base| reference_changes(&base, &result))
                .unwrap_or(Value::Null)
        };
        if let Some(panel) = self.wb_mut().panels.table_comparison.as_mut() {
            panel.preview = Some(ComparisonPreview {
                context,
                candidate: Box::new(candidate),
                membership,
            });
        }
        cx.notify();
        json!({"state":"preview","comparison":self.table_comparison_context()})
    }

    pub(crate) fn show_comparison_view(&mut self, cx: &mut Context<Self>) {
        if self.wb().panels.table_comparison.is_some() {
            self.show_document_sidebar();
        } else {
            self.status = Some(text("xlsx.compare.select-row"));
        }
        cx.notify();
    }

    fn finish_comparison_preview(&mut self, expected: u64, apply: bool, cx: &mut Context<Self>) {
        let current = self
            .table_comparison_context()
            .and_then(|value| value["context_id"].as_str().map(str::to_owned));
        if let Some(panel) = self.wb_mut().panels.table_comparison.as_mut()
            && panel
                .preview
                .as_ref()
                .is_some_and(|preview| preview.candidate.identity == expected)
            && let Some(preview) = panel.preview.take()
            && apply
            && current.as_deref() == Some(preview.context.as_str())
        {
            panel.pins = preview.candidate.pins;
            panel.metric = preview.candidate.metric;
            panel.breakdown = preview.candidate.breakdown;
            panel.conditions = preview.candidate.conditions;
            panel.reset_result();
        }
        cx.notify();
    }

    fn comparison_source_cell(&self) -> Option<(SlideId, u32, u32)> {
        if let Some(shape) = self.selection {
            return self.chart_drill_target(shape)?.value_source();
        }
        let (column, row) = self.current_cell()?;
        Some((self.current_slide, column, row))
    }

    pub(crate) fn pin_table_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_cell_edit(cx);
        self.commit_edit(window, cx);
        let Some((slide, column, row)) = self.comparison_source_cell() else {
            self.status = Some(text("xlsx.compare.select-row"));
            return cx.notify();
        };
        let Some((_, sheet)) = self.presentation().slide(slide).and_then(sheet_of) else {
            return;
        };
        let Some(table) = sheet
            .tables
            .iter()
            .find(|table| {
                (table.range.first_column..=table.range.last_column).contains(&column)
                    && data_rows(table).is_some_and(|(first, last)| (first..=last).contains(&row))
            })
            .filter(|table| table.columns.len() >= 2)
        else {
            self.status = Some(text("xlsx.compare.select-row"));
            return cx.notify();
        };
        let current = self.wb().panels.table_comparison.as_ref();
        let open = current.filter(|panel| panel.slide == slide && panel.table == table.name);
        if self.sidebar_open && current.is_some() && open.is_none() {
            self.status = Some(text("xlsx.compare.same-table"));
            return cx.notify();
        }
        let new = open.is_none().then(|| {
            let is_numeric = |column| {
                sheet
                    .cell(row, column)
                    .and_then(|cell| cell.value.as_number())
                    .is_some()
            };
            let first_measure = table.range.first_column + 1;
            let measure = if column >= first_measure && is_numeric(column) {
                column
            } else {
                (first_measure..=table.range.last_column)
                    .find(|&column| is_numeric(column))
                    .unwrap_or(first_measure)
            };
            let metric = table
                .columns
                .get((measure - table.range.first_column) as usize)
                .unwrap_or(&table.columns[1])
                .clone();
            TableComparison::new(slide, table, metric)
        });
        let panel = open
            .or(new.as_ref())
            .expect("current or newly opened comparison");
        let key = panel
            .columns(table)
            .and_then(|columns| sheet.cell(row, columns.entity))
            .and_then(|cell| dimension(&cell.value));
        if let Some(panel) = new {
            self.begin_sheet_settings();
            self.wb_mut().panels.table_comparison = Some(panel);
        }
        self.show_document_sidebar();
        let panel = self
            .wb_mut()
            .panels
            .table_comparison
            .as_mut()
            .expect("open comparison");
        self.status = match key {
            Some(key) if panel.pins.contains(&key) => None,
            Some(_) if panel.pins.len() >= MAX_PINS => Some(text("xlsx.compare.limit")),
            Some(key) => {
                panel.pins.push(key);
                panel.reset_result();
                None
            }
            None => Some(text("xlsx.compare.empty-key")),
        };
        cx.notify();
    }

    fn set_comparison_column(
        &mut self,
        field: Field,
        value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.wb_mut().panels.table_comparison.as_mut() else {
            return;
        };
        match (field, value) {
            (Field::Entity, Some(value)) if panel.entity != value => {
                if panel.metric == value {
                    panel.metric = panel.entity.clone();
                }
                panel.conditions.measure = Measure::default();
                panel.entity = value;
                panel.pins.clear();
            }
            (Field::Metric, Some(value)) if panel.entity != value && panel.metric != value => {
                panel.metric = value;
                panel.conditions.measure = Measure::default();
            }
            (Field::Breakdown, value) => panel.breakdown = value,
            _ => return,
        }
        if panel
            .breakdown
            .as_ref()
            .is_some_and(|name| name == &panel.metric || name == &panel.entity)
        {
            panel.breakdown = None;
        }
        panel.reset_result();
        cx.notify();
    }

    fn update_comparison_pin(&mut self, index: usize, make_base: bool, cx: &mut Context<Self>) {
        let Some(panel) = self
            .wb_mut()
            .panels
            .table_comparison
            .as_mut()
            .filter(|panel| index < panel.pins.len())
        else {
            return;
        };
        let key = panel.pins.remove(index);
        if make_base {
            panel.pins.insert(0, key);
        }
        panel.reset_result();
        self.status = None;
        cx.notify();
    }

    fn page_comparison(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(panel) = self.wb_mut().panels.table_comparison.as_mut() {
            panel.page = page;
            cx.notify();
        }
    }

    fn jump_to_comparison_value(
        &mut self,
        slide: SlideId,
        column: u32,
        row: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.jump_to_cell_range(
            slide,
            CellRange {
                first_column: column,
                last_column: column,
                first_row: row,
                last_row: row,
            },
            window,
            cx,
        );
    }

    pub(crate) fn table_comparison_panel(&self, cx: &mut Context<Self>) -> Option<SidebarPanel> {
        let panel = self.wb().panels.table_comparison.as_ref()?;
        let body = v_flex().gap_3().p_3();
        let title = text("xlsx.compare.title");
        let source = self
            .presentation()
            .slide(panel.slide)
            .and_then(sheet_of)
            .and_then(|(_, sheet)| {
                sheet
                    .tables
                    .iter()
                    .find(|table| table.name == panel.table)
                    .map(|table| (sheet, table))
            });
        let Some((sheet, table)) = source else {
            return Some(SidebarPanel {
                title,
                body: body
                    .child(text("xlsx.compare.table-unavailable"))
                    .into_any_element(),
            });
        };

        let settings =
            v_flex()
                .gap_3()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(if panel.conditions.filters.is_empty() {
                            format("xlsx.compare.scope", &[("table", &panel.table)])
                        } else {
                            format(
                                "xlsx.compare.filtered-scope",
                                &[
                                    ("table", &panel.table),
                                    ("filters", &display_filters(&panel.conditions.filters)),
                                ],
                            )
                        }),
                )
                .child(picker(Field::Entity, panel, table, cx))
                .child(picker(Field::Metric, panel, table, cx))
                .child(picker(Field::Breakdown, panel, table, cx))
                .child(
                    action_button("compare-add")
                        .small()
                        .label(text("xlsx.compare.add"))
                        .on_click(cx.listener(|editor, _, window, cx| {
                            editor.pin_table_comparison(window, cx)
                        })),
                );
        let Some(columns) = panel.columns(table) else {
            return Some(SidebarPanel {
                title,
                body: body
                    .child(settings)
                    .child(text("xlsx.compare.column-unavailable"))
                    .into_any_element(),
            });
        };
        if panel.pins.is_empty() {
            return Some(SidebarPanel {
                title,
                body: body
                    .child(settings)
                    .child(text("xlsx.compare.select-row"))
                    .into_any_element(),
            });
        }

        let comparison = panel.result(sheet, table, columns);
        let body = if let Some(preview) = &panel.preview {
            let expected = preview.candidate.identity;
            let mut review = v_flex()
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .p_3()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(text("xlsx.compare.preview")),
                );
            if preview.context == panel.context_id(self.file_id, sheet, table)
                && let Some(columns) = preview.candidate.columns(table)
                && let Some(candidate) = preview.candidate.result(sheet, table, columns)
            {
                let candidate_filters = &preview.candidate.conditions.filters;
                review = review
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(preview.candidate.metric.clone()),
                    )
                    .child(measure_label(&preview.candidate.conditions.measure))
                    .child(if candidate_filters.is_empty() {
                        format("xlsx.compare.scope", &[("table", &panel.table)])
                    } else {
                        format(
                            "xlsx.compare.filtered-scope",
                            &[
                                ("table", &panel.table),
                                ("filters", &display_filters(candidate_filters)),
                            ],
                        )
                    });
                if let Some(reference) = preview.candidate.conditions.reference.as_ref() {
                    review = review.child(reference_label(reference, &candidate));
                    if let Some(applied) =
                        panel.conditions.reference.as_ref().zip(comparison.as_ref())
                    {
                        let before = applied.1.median(applied.0.minimum_entities);
                        let after = candidate.median(reference.minimum_entities);
                        review = review.child(div().text_sm().child(format(
                            "xlsx.compare.reference-change",
                            &[
                                ("before", &display_number(before, false)),
                                ("after", &display_number(after, false)),
                            ],
                        )));
                    }
                    if panel.conditions.reference.is_some() && !preview.membership.is_null() {
                        review = review.child(
                            div().text_sm().child(format(
                                "xlsx.compare.membership",
                                &[
                                    (
                                        "added",
                                        &preview.membership["added"]["count"]
                                            .as_u64()
                                            .unwrap_or_default(),
                                    ),
                                    (
                                        "removed",
                                        &preview.membership["removed"]["count"]
                                            .as_u64()
                                            .unwrap_or_default(),
                                    ),
                                ],
                            )),
                        );
                    }
                }
                for (pin, total) in preview.candidate.pins.iter().zip(&candidate.totals) {
                    let previous = panel
                        .pins
                        .iter()
                        .position(|key| key == pin)
                        .and_then(|index| comparison.as_ref()?.totals[index].value());
                    review = review.child(div().text_sm().child(format(
                        "xlsx.compare.preview-change",
                        &[
                            ("key", &present_label(pin)),
                            ("before", &display_number(previous, false)),
                            ("after", &display_number(total.value(), false)),
                        ],
                    )));
                }
                if let Some((category, _)) = candidate
                    .details
                    .first()
                    .filter(|_| candidate.totals.len() > 1)
                {
                    review = review.child(div().text_sm().child(format(
                        "xlsx.compare.largest-breakdown",
                        &[("category", &present_label(category))],
                    )));
                }
                review = review.child(
                    action_button("compare-preview-apply")
                        .small()
                        .label(text("xlsx.compare.preview-apply"))
                        .on_click(cx.listener(move |editor, _, _, cx| {
                            editor.finish_comparison_preview(expected, true, cx)
                        })),
                );
            } else {
                review = review.child(text("xlsx.compare.preview-stale"));
            }
            review = review.child(
                action_button("compare-preview-discard")
                    .small()
                    .label(text("xlsx.compare.preview-discard"))
                    .on_click(cx.listener(move |editor, _, _, cx| {
                        editor.finish_comparison_preview(expected, false, cx)
                    })),
            );
            body.child(review)
        } else {
            body
        };
        let body = body.child(settings);
        let Some(comparison) = comparison else {
            return Some(SidebarPanel {
                title,
                body: body
                    .child(text("xlsx.compare.conditions-invalid"))
                    .into_any_element(),
            });
        };
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let body = body.child(
            action_button("compare-recipe-save")
                .small()
                .label(text("xlsx.compare.recipe-save"))
                .on_click(
                    cx.listener(|editor, _, window, cx| editor.save_comparison_recipe(window, cx)),
                ),
        );
        let body = body
            .child(measure_label(&panel.conditions.measure))
            .child(comparison_totals(
                panel,
                columns.metric,
                &comparison.totals,
                cx,
            ));
        let body = body.when_some(panel.conditions.reference.as_ref(), |body, reference| {
            body.child(reference_label(reference, &comparison))
        });
        let body = body.when(
            panel.pins.len() > 1 && !comparison.details.is_empty(),
            |body| body.child(comparison_details(panel, columns.metric, &comparison, cx)),
        );
        Some(SidebarPanel {
            title,
            body: body.into_any_element(),
        })
    }
}

fn measure_label(measure: &Measure) -> impl IntoElement {
    let aggregation = match &measure.denominator {
        Some(column) => format("xlsx.compare.ratio", &[("column", column)]),
        None => text("xlsx.compare.sum").to_string(),
    };
    h_flex()
        .gap_2()
        .text_sm()
        .child(aggregation)
        .when((measure.scale - 1.0).abs() > 0.0, |line| {
            line.child(format!("× {}", measure.scale))
        })
        .when(!measure.unit.is_empty(), |line| {
            line.child(measure.unit.clone())
        })
}

fn picker(
    field: Field,
    panel: &TableComparison,
    table: &SheetTable,
    cx: &Context<BaseEditor>,
) -> impl IntoElement {
    let (id, label, selected) = match field {
        Field::Entity => ("compare-entity", "xlsx.compare.entity", Some(&panel.entity)),
        Field::Metric => ("compare-metric", "xlsx.compare.metric", Some(&panel.metric)),
        Field::Breakdown => (
            "compare-breakdown",
            "xlsx.compare.breakdown",
            panel.breakdown.as_ref(),
        ),
    };
    let none = text("xlsx.compare.none");
    let mut options = Vec::new();
    if let Field::Breakdown = field {
        options.push(
            DropdownItem::new(none.clone())
                .checked(selected.is_none())
                .on_select(std::rc::Rc::new(move |editor, _, cx| {
                    editor.set_comparison_column(field, None, cx)
                })),
        );
    }
    options.extend(
        table
            .columns
            .iter()
            .filter(|name| match field {
                Field::Entity => true,
                Field::Metric => **name != panel.entity,
                Field::Breakdown => **name != panel.entity && **name != panel.metric,
            })
            .map(|name| {
                let value = name.clone();
                DropdownItem::new(name.clone())
                    .checked(selected == Some(name))
                    .on_select(std::rc::Rc::new(move |editor, _, cx| {
                        editor.set_comparison_column(field, Some(value.clone()), cx)
                    }))
            }),
    );
    let value = selected.map_or(none, |name| SharedString::from(name.to_owned()));
    dropdown_row(
        text(label),
        Dropdown::new(id, value, options, &cx.weak_entity())
            .wide()
            .into_any_element(),
    )
}

fn evidence_link(
    id: String,
    slide: SlideId,
    column: u32,
    total: &Total,
    cx: &mut Context<BaseEditor>,
) -> impl IntoElement {
    h_flex().gap_1().when_some(total.first, |row_view, row| {
        row_view.child(
            action_button(SharedString::from(id))
                .small()
                .label(ibis_doc_model::cell_name(column, row))
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.jump_to_comparison_value(slide, column, row, window, cx);
                })),
        )
    })
}

fn comparison_totals(
    panel: &TableComparison,
    column: u32,
    totals: &[Total],
    cx: &mut Context<BaseEditor>,
) -> impl IntoElement {
    let theme = cx.theme();
    let (border, muted, muted_text, primary, accent) = (
        theme.border,
        theme.muted,
        theme.muted_foreground,
        theme.primary,
        theme.info,
    );
    let base = totals[0].value();
    let (low, high) = totals
        .iter()
        .filter_map(Total::value)
        .fold((0.0_f64, 0.0_f64), |(lo, hi), value| {
            (lo.min(value), hi.max(value))
        });
    let magnitude = high.max(-low).max(f64::MIN_POSITIVE);
    let span = high / magnitude - low / magnitude;
    let position = |value: f64| {
        if span > 0.0 {
            ((value / magnitude - low / magnitude) / span) as f32
        } else {
            0.0
        }
    };
    let zero = position(0.0);
    let mut section = v_flex().gap_2();
    for (i, (pin, total)) in panel.pins.iter().zip(totals).enumerate() {
        let value = total.value();
        let delta = difference(base, value);
        let rate = difference_rate(base, delta).map_or_else(
            || "—".to_owned(),
            |value| format!("{}%", display_number(Some(value), true)),
        );
        let color = if i == 0 { primary } else { accent };
        let mut label = h_flex().gap_1().items_center().child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(present_label(pin)),
        );
        if i == 0 {
            label = label.child(
                div()
                    .text_xs()
                    .text_color(muted_text)
                    .child(text("xlsx.compare.baseline")),
            );
        } else {
            label = label.child(
                action_button(SharedString::from(format!("compare-baseline-{i}")))
                    .small()
                    .label(text("xlsx.compare.set-baseline"))
                    .on_click(cx.listener(move |editor, _, _, cx| {
                        editor.update_comparison_pin(i, true, cx)
                    })),
            );
        }
        label = label.child(
            action_button(SharedString::from(format!("compare-remove-{i}")))
                .small()
                .label(text("xlsx.compare.remove"))
                .on_click(
                    cx.listener(move |editor, _, _, cx| editor.update_comparison_pin(i, false, cx)),
                ),
        );
        let track = div()
            .relative()
            .h(px(7.))
            .bg(muted)
            .rounded_sm()
            .child(
                div()
                    .absolute()
                    .left(relative(zero))
                    .w(px(1.))
                    .h_full()
                    .bg(muted_text),
            )
            .when_some(value, |track, value| {
                let end = position(value);
                track.child(
                    div()
                        .absolute()
                        .left(relative(end.min(zero)))
                        .w(relative((end - zero).abs()))
                        .h_full()
                        .bg(color)
                        .rounded_sm(),
                )
            });
        section = section.child(
            v_flex()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .p_2()
                .child(label)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(display_number(value, false)),
                        )
                        .when(i != 0, |line| {
                            line.child(div().text_sm().text_color(muted_text).child(format(
                                "xlsx.compare.delta",
                                &[("delta", &display_number(delta, true)), ("rate", &rate)],
                            )))
                        }),
                )
                .child(track)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(div().text_xs().text_color(muted_text).child(format(
                            "xlsx.compare.counts",
                            &[("count", &total.count), ("skipped", &total.skipped)],
                        )))
                        .child(evidence_link(
                            format!("compare-source-{i}"),
                            panel.slide,
                            column,
                            total,
                            cx,
                        )),
                ),
        );
    }
    section
}

fn comparison_details(
    panel: &TableComparison,
    column: u32,
    comparison: &Comparison,
    cx: &mut Context<BaseEditor>,
) -> impl IntoElement {
    let assignments = &comparison.details;
    let last = (assignments.len() - 1) / DETAIL_PAGE_SIZE;
    let page = panel.page.min(last);
    let border = cx.theme().border;
    let muted_text = cx.theme().muted_foreground;
    let mut section = v_flex().gap_2().child(
        div()
            .font_weight(FontWeight::SEMIBOLD)
            .child(text("xlsx.compare.details")),
    );
    for (offset, (category, values)) in assignments
        .iter()
        .skip(page * DETAIL_PAGE_SIZE)
        .take(DETAIL_PAGE_SIZE)
        .enumerate()
    {
        let base = values[0].contribution(&comparison.totals[0]);
        let mut list = v_flex()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(present_label(category)),
            );
        for (i, (value, overall)) in values.iter().zip(&comparison.totals).enumerate() {
            let contribution = value.contribution(overall);
            let numbers = if i == 0 {
                display_number(contribution, false)
            } else {
                format(
                    "xlsx.compare.detail-delta",
                    &[
                        ("value", &display_number(contribution, false)),
                        (
                            "delta",
                            &display_number(difference(base, contribution), true),
                        ),
                    ],
                )
                .to_string()
            };
            list = list.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted_text)
                            .child(present_label(&panel.pins[i])),
                    )
                    .child(div().text_sm().child(numbers))
                    .child(evidence_link(
                        format!("compare-detail-{offset}-{i}"),
                        panel.slide,
                        column,
                        value,
                        cx,
                    )),
            );
        }
        section = section.child(list);
    }
    section.when(last > 0, |section| {
        section.child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    action_button("compare-detail-previous")
                        .small()
                        .label(text("xlsx.compare.previous"))
                        .disabled(page == 0)
                        .on_click(cx.listener(move |editor, _, _, cx| {
                            editor.page_comparison(page.saturating_sub(1), cx)
                        })),
                )
                .child(div().text_sm().text_color(muted_text).child(format!(
                    "{} / {}",
                    page + 1,
                    last + 1
                )))
                .child(
                    action_button("compare-detail-next")
                        .small()
                        .label(text("xlsx.compare.next"))
                        .disabled(page == last)
                        .on_click(cx.listener(move |editor, _, _, cx| {
                            editor.page_comparison(page + 1, cx)
                        })),
                ),
        )
    })
}

#[cfg(any(
    test,
    all(
        feature = "scenarios",
        any(target_os = "macos", target_os = "linux", windows)
    )
))]
fn comparison_fixture() -> (SheetTable, Vec<ibis_doc_model::CellEdit>) {
    let txt = |value: &str| CellValue::Text(value.to_owned());
    let num = CellValue::Number;
    let table = SheetTable {
        name: "Bookings".into(),
        range: CellRange {
            first_row: 0,
            last_row: 9,
            first_column: 0,
            last_column: 2,
        },
        header_rows: 1,
        totals_rows: 1,
        columns: vec!["Branch".into(), "Revenue".into(), "Product".into()],
        style: None,
        filter: None,
        totals: Vec::new(),
    };
    let edits = [
        [txt("Branch"), txt("Revenue"), txt("Product")],
        [txt("North"), num(60.0), txt("Service")],
        [txt("North"), num(40.0), txt("License")],
        [txt("West"), num(115.0), txt("Service")],
        [txt("West"), num(0.0), txt("Equipment")],
        [txt("West"), CellValue::Empty, txt("License")],
        [txt("South"), num(-15.0), txt("Service")],
        [txt("East"), num(33.0), txt("Service")],
        [num(0.0), num(50.0), CellValue::Empty],
        [txt("North"), num(999.0), txt("Total row")],
    ]
    .into_iter()
    .enumerate()
    .flat_map(|(row, values)| {
        values
            .into_iter()
            .enumerate()
            .map(move |(column, value)| ibis_doc_model::CellEdit {
                row: row as u32,
                column: column as u32,
                input: ibis_doc_model::CellInput::Value(value),
            })
    })
    .collect();
    (table, edits)
}

#[cfg(test)]
mod tests {
    use super::{
        Columns, CompiledConditions, Total, compare, comparison_fixture, difference,
        difference_rate, dimension,
    };
    use ibis_doc_model::{CellInput, CellKind, CellValue, Sheet, SheetCell};

    #[test]
    fn table_compare_reconciles_entities_and_keeps_absence_distinct_from_missing_and_zero() {
        let (table, edits) = comparison_fixture();
        let sheet = Sheet {
            cells: edits
                .into_iter()
                .map(|edit| {
                    let CellInput::Value(value) = edit.input else {
                        unreachable!()
                    };
                    SheetCell {
                        row: edit.row,
                        column: edit.column,
                        value,
                        text: String::new(),
                        kind: CellKind::Text,
                        formula: None,
                        style: 0,
                        phonetic: None,
                        runs: None,
                    }
                })
                .collect::<Vec<_>>()
                .into(),
            ..Default::default()
        };
        let pins = [
            CellValue::Text("North".into()),
            CellValue::Text("West".into()),
            dimension(&CellValue::Number(-0.0)).unwrap(),
        ];
        let result = compare(
            &sheet,
            &table,
            Columns {
                entity: 0,
                metric: 1,
                breakdown: Some(2),
            },
            &pins,
            &CompiledConditions {
                filters: vec![],
                denominator: None,
                scale: 1.0,
                reference: None,
            },
        );
        assert_eq!(
            result.totals.iter().map(Total::value).collect::<Vec<_>>(),
            [Some(100.0), Some(115.0), Some(50.0)]
        );
        assert_eq!(
            (
                result.totals[1].count,
                result.totals[1].skipped,
                result.totals[1].first
            ),
            (2, 1, Some(3))
        );
        assert_eq!(result.details[0].0, CellValue::Text("Service".into()));
        let equipment = &result
            .details
            .iter()
            .find(|(key, _)| *key == CellValue::Text("Equipment".into()))
            .unwrap()
            .1;
        assert_eq!(equipment[0].contribution(&result.totals[0]), Some(0.0));
        assert!(equipment[0].first.is_none());
        assert_eq!(equipment[1].value(), Some(0.0));
        assert_eq!(equipment[1].first, Some(4));
        let license = &result
            .details
            .iter()
            .find(|(key, _)| *key == CellValue::Text("License".into()))
            .unwrap()
            .1;
        assert_eq!(license[0].value(), Some(40.0));
        assert_eq!(license[1].contribution(&result.totals[1]), None);
        assert_eq!(license[1].first, Some(5));
        assert_eq!(
            result
                .details
                .iter()
                .find(|(key, _)| *key == CellValue::Empty)
                .unwrap()
                .1[2]
                .value(),
            Some(50.0)
        );
    }

    #[test]
    fn table_compare_uses_the_same_rows_for_both_sums() {
        let mut total = Total::new(&CompiledConditions {
            filters: vec![],
            denominator: Some(4),
            scale: 100.0,
            reference: None,
        });
        total.add(1, Some(5.0), Some(10.0));
        total.add(2, Some(10.0), Some(90.0));
        total.add(3, Some(5.0), Some(0.0));
        total.add(4, None, Some(90.0));
        total.add(5, Some(4.0), Some(-1.0));
        assert_eq!(total.value(), Some(15.0));
        assert_eq!(total.denominator, Some(100.0));
        assert_eq!((total.count, total.skipped), (2, 3));
    }

    #[test]
    fn table_compare_reports_differences_for_negative_and_zero_baselines() {
        let delta = difference(Some(-100.0), Some(-75.0));
        assert_eq!(delta, Some(25.0));
        assert_eq!(difference_rate(Some(-100.0), delta), Some(25.0));
        assert_eq!(difference(Some(0.0), Some(9.0)), Some(9.0));
        assert_eq!(difference_rate(Some(0.0), Some(9.0)), None);
        assert_eq!(difference(Some(-f64::MAX), Some(f64::MAX)), None);
        assert_eq!(difference(None, Some(0.0)), None);
    }
}

#[cfg(all(
    feature = "scenarios",
    any(target_os = "macos", target_os = "linux", windows)
))]
pub(crate) fn table_comparison_scenario() {
    use crate::shell::scenario::{Scenario, button_probe};
    use ibis_doc_model::{Command, EmuRect, Shape, ShapeKind, SheetCommand};

    let _probe = button_probe::Probe::new();
    let mut scene = Scenario::new_document(ibis_formats::Kind::Workbook);
    scene.size(1380., 900.);
    let data_sheet = scene.with(|editor, _| editor.current_slide);
    let (table, edits) = comparison_fixture();
    scene.update(|editor, _, cx| {
        editor.run_sheet(
            vec![
                Command::Sheet(SheetCommand::SetCells {
                    sheet: data_sheet,
                    edits,
                }),
                Command::Sheet(SheetCommand::SetTable {
                    sheet: data_sheet,
                    index: 0,
                    table: Some(table),
                    cells: Vec::new(),
                }),
            ],
            cx,
        );
    });
    scene.update(|editor, window, cx| editor.insert_sheet(window, cx));
    let chart_sheet = scene.with(|editor, _| editor.current_slide);
    scene.update(|editor, _, cx| {
        let data_name = editor
            .presentation()
            .slide(data_sheet)
            .unwrap()
            .name
            .as_deref()
            .unwrap();
        let kind = ibis_formats::NewChartKind::ClusteredColumn;
        let range = CellRange {
            first_column: 0,
            last_column: 1,
            first_row: 0,
            last_row: 4,
        };
        let refs = ibis_formats::refs_for_new_chart(
            editor.presentation(),
            &ibis_formats::quote_sheet(data_name),
            range,
            kind,
        );
        let template = crate::shell::chart_insert::blank_presentation_chart(kind).unwrap();
        let mut chart =
            ibis_formats::sheet_chart_from_data(&template, editor.presentation(), &refs);
        chart.excel_layout = true;
        let shape = Shape::new(
            editor.document.ids().new_shape_id(),
            EmuRect::new(250_000, 250_000, 4_572_000, 2_743_200),
            ShapeKind::Chart(Box::new(chart)),
        );
        let index = editor.slide().shapes.len();
        editor.run_sheet(
            vec![Command::InsertShape {
                slide: chart_sheet,
                shapes: vec![(index, shape)],
            }],
            cx,
        );
    });
    scene.update(|editor, window, cx| {
        editor.select_slide(data_sheet, window, cx);
        editor.set_cell(1, 1);
    });
    scene.menu("xlsx.compare.add");
    scene.with(|editor, _| {
        let panel = editor
            .wb()
            .panels
            .table_comparison
            .as_ref()
            .unwrap_or_else(|| {
                panic!(
                    "comparison did not open: {:?}, cell {:?}, shape {:?}",
                    editor.status,
                    editor.current_cell(),
                    editor.selection
                );
            });
        assert_eq!(
            panel.pins,
            [CellValue::Text("North".into())],
            "{:?}",
            editor.status
        );
        assert!(editor.sidebar_open);
        assert!(!editor.is_ai_assistant_open());
        assert!(
            panel.result.borrow().is_some(),
            "the comparison panel did not render (pane shown {}, last title {:?}, table {:?}, fields {:?})",
            editor.right_pane.shown,
            crate::shell::chrome::LAST_SIDEBAR_TITLE.with(|title| title.borrow().clone()),
            panel.table,
            (&panel.entity, &panel.metric),
        );
    });
    assert!(
        button_probe::bounds("compare-source-0").is_some(),
        "{:?}",
        button_probe::all()
    );

    scene.update(|editor, window, cx| editor.select_slide(chart_sheet, window, cx));
    let west_bar = scene.with(|editor, _| {
        let shape = editor
            .slide()
            .shapes
            .iter()
            .find(|shape| matches!(shape.kind, ShapeKind::Chart(_)))
            .unwrap();
        let ShapeKind::Chart(chart) = &shape.kind else {
            unreachable!()
        };
        let layout = editor.slide_layout().unwrap();
        let frame = editor.display_frame(shape);
        let area = EmuRect {
            x: 0,
            y: 0,
            ..frame
        };
        for y in (8..(frame.height as f32 * layout.scale) as i32).step_by(8) {
            for x in (8..(frame.width as f32 * layout.scale) as i32).step_by(8) {
                let local = point(px(x as f32), px(y as f32));
                if crate::render::chart_view::chart_bar_at(
                    chart,
                    area,
                    layout.scale,
                    &editor.resources,
                    local,
                ) == Some((0, 2))
                {
                    let screen = layout.origin
                        + editor.main_pane_lead()
                        + point(
                            px(frame.x as f32 * layout.scale),
                            px(frame.y as f32 * layout.scale),
                        )
                        + local;
                    return (f32::from(screen.x), f32::from(screen.y));
                }
            }
        }
        panic!("West bar is missing");
    });
    scene.click(west_bar);
    button_probe::click(&mut scene, "compare-add");
    scene.with(|editor, _| {
        let panel = editor.wb().panels.table_comparison.as_ref().unwrap();
        assert_eq!(
            panel.pins,
            [
                CellValue::Text("North".into()),
                CellValue::Text("West".into())
            ]
        );
        let cache = panel.result.borrow();
        let (_, result) = cache.as_ref().unwrap();
        assert_eq!(result.totals[1].value(), Some(115.0));
    });

    button_probe::click(&mut scene, "compare-source-1");
    assert_eq!(
        scene.with(|editor, _| (editor.current_slide, editor.current_cell())),
        (data_sheet, Some((1, 3)))
    );
    button_probe::click(&mut scene, "compare-baseline-1");
    scene.update(|editor, _, cx| {
        editor.set_comparison_column(Field::Breakdown, Some("Product".into()), cx)
    });
    scene.with(|editor, _| {
        let panel = editor.wb().panels.table_comparison.as_ref().unwrap();
        assert_eq!(panel.pins[0], CellValue::Text("West".into()));
        let cache = panel.result.borrow();
        assert_eq!(
            cache.as_ref().unwrap().1.details[0].0,
            CellValue::Text("Service".into())
        );
    });
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let original = scene.update(|editor, window, cx| {
            editor.stage_scenario_workbook_tool("get_workbook_context", json!({}), window, cx)
        });
        let original = &original["table_comparison"];
        assert_eq!(original["selected_key"], "West");
        assert_eq!(original["applied"]["baseline"], "West");
        let live = scene.update(|editor, _, cx| {
            <crate::Workbook as crate::shell::format::FormatEditor>::live_analysis(editor, None, cx)
        });
        assert_eq!(
            live["table_comparison"]["context_id"],
            original["context_id"]
        );
        let preview_request = json!({
            "context_id":original["context_id"],"baseline":"North","breakdown":"Product",
            "filters":[{"column":"Product","values":["Service"]}],
            "reference":{"label":"Service peers","minimum_entities":2},
        });
        let proposed = scene.update(|editor, window, cx| {
            editor.stage_scenario_workbook_tool(
                "xlsx_preview_table_comparison",
                preview_request.clone(),
                window,
                cx,
            )
        });
        assert_eq!(proposed["state"], "preview", "{proposed}");
        let comparison = &proposed["comparison"];
        assert_eq!(
            comparison["applied"]["targets"][0]["value"].as_f64(),
            Some(115.0)
        );
        assert_eq!(
            comparison["candidate"]["targets"][0]["value"].as_f64(),
            Some(60.0)
        );
        assert_eq!(
            comparison["candidate"]["reference"]["median"].as_f64(),
            Some(9.0)
        );
        assert_eq!(
            comparison["candidate"]["reference"]["quartiles"],
            json!([-3.0, 21.0])
        );
        assert_eq!(
            comparison["candidate"]["reference_membership"]["added"]["count"],
            2
        );
        scene.menu("xlsx.compare.show");
        scene.screenshot("comparison-candidate");
        button_probe::click(&mut scene, "compare-preview-apply");
        scene.with(|editor, _| {
            let applied = editor.table_comparison_context().unwrap();
            assert_eq!(applied["applied"]["baseline"], "North");
            assert_eq!(
                applied["applied"]["targets"][1]["difference"].as_f64(),
                Some(55.0)
            );
            assert!(applied["candidate"].is_null());
        });
        let stale = scene.update(|editor, window, cx| {
            editor.stage_scenario_workbook_tool(
                "xlsx_preview_table_comparison",
                preview_request,
                window,
                cx,
            )
        });
        assert_eq!(stale["state"], "stale");
        scene.menu("xlsx.compare.show");

        let alternative = scene.update(|editor, _, cx| {
            let context = editor.table_comparison_context().unwrap();
            editor.preview_table_comparison(
                &json!({
                    "context_id":context["context_id"],
                    "reference":{"label":"East peer","minimum_entities":1,
                        "filters":[{"column":"Branch","values":["East"]}]},
                }),
                cx,
            )
        });
        let candidate = &alternative["comparison"]["candidate"];
        assert_eq!(candidate["reference"]["median"].as_f64(), Some(33.0));
        assert_eq!(
            candidate["reference_membership"]["removed"]["sample"],
            json!(["South"])
        );
        scene.screenshot("comparison-reference-candidate");
        button_probe::click(&mut scene, "compare-preview-discard");

        let saved = scene.with(|editor, _| editor.comparison_recipe().unwrap());
        let files = tempfile::tempdir().unwrap();
        let path = files.path().join("comparison.json");
        recipe::write_recipe(&path, &saved).unwrap();
        scene.update(|editor, _, cx| {
            let saved = recipe::read_recipe(&path).unwrap();
            assert!(editor.rerun_comparison_recipe(saved, cx).unwrap());
            editor.run_sheet(
                vec![Command::Sheet(SheetCommand::SetCells {
                    sheet: data_sheet,
                    edits: vec![ibis_doc_model::CellEdit {
                        row: 1,
                        column: 1,
                        input: ibis_doc_model::CellInput::Value(CellValue::Number(75.0)),
                    }],
                })],
                cx,
            );
            let saved = recipe::read_recipe(&path).unwrap();
            assert!(!editor.rerun_comparison_recipe(saved, cx).unwrap());
            let applied = editor.table_comparison_context().unwrap();
            assert_eq!(
                applied["applied"]["targets"][0]["value"].as_f64(),
                Some(75.0)
            );
        });
    }

    scene.screenshot("comparison-with-breakdown");
    button_probe::click(&mut scene, "compare-remove-1");
    assert_eq!(
        scene.with(|editor, _| editor
            .wb()
            .panels
            .table_comparison
            .as_ref()
            .unwrap()
            .pins
            .len()),
        1
    );
}
