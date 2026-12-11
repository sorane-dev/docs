// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The `xlsx_*` tools (design 6.3). A sheet is named by its tab; a range is A1 text.

use ibis_calc::CellValue;
use ibis_doc_model::Presentation;
use ibis_doc_model::ai_sheet::parse_cell_input;
use ibis_doc_model::sheet::{CellRange, Sheet};
use ibis_formats::Kind;
use serde_json::{Value, json};

use crate::a1::{column_name, parse_range, range_text};
use crate::catalog::{Access, Tool, boolean, document_id, integer, object, string};
use crate::error::ToolError;
use crate::service::{Args, ToolDocument, Service};

/// Defaults and per-call limits supplied by the workbook tool's caller.
#[derive(Clone, Copy, Default)]
pub struct WorkbookToolContext {
    pub active_sheet: Option<SlideId>,
    pub max_read_cells: Option<usize>,
    pub max_clear_contents_cells: Option<usize>,
}

pub(crate) fn workbook_document<'a>(service: &'a mut Service, id: &str) -> Result<&'a mut ToolDocument, ToolError> {
    let open = service.tool_document(id)?;
    if open.kind != Kind::Workbook {
        return Err(ToolError::new("unsupported_operation", "this tool is for an xlsx workbook"));
    }
    Ok(open)
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        crate::tools_query_reports::LIST_QUERY_REPORTS,
        crate::tools_pivot::LIST_PIVOTS,
        Tool { name: "xlsx_list_sheets", description: "The sheets of the workbook in order, hidden ones too: name, state (visible, hidden, very_hidden), used range, whether the sheet is protected, and whether the workbook structure is locked.", access: Access::Read, returns_content: false, schema: &|| object(&[document_id()], &["document_id"]), run: list_sheets },
        Tool { name: "xlsx_get_used_range", description: "The range of a sheet that holds anything, and its hidden rows and columns.", access: Access::Read, returns_content: false, schema: &|| object(&[document_id(), ("sheet", string("The sheet's name."))], &["document_id", "sheet"]), run: get_used_range },
        Tool {
            name: "xlsx_get_cells",
            description: "The cells of a range, row by row: value (calculated), formula, or text (as shown). Formula mode returns the calculated value when sheet protection hides the formula. Paged by rows.",
            access: Access::Read,
            returns_content: true,
            schema: &|| {
                object(
                    &[
                        document_id(),
                        ("sheet", string("The sheet's name.")),
                        ("range", string("A1 range, e.g. B2:D10.")),
                        ("kind", json!({ "enum": ["value", "formula", "text", "format"], "description": "value (default), formula, text (as shown) or format (the cell's format: font, colours, borders, alignment...)." })),
                        ("offset", integer("The first row of the page (0-based, from the range's first row).")),
                        ("limit", integer("The most rows.")),
                    ],
                    &["document_id", "sheet", "range"],
                )
            },
            run: get_cells,
        },
        Tool {
            name: "xlsx_list_sheet_rules",
            description: "List data validation and conditional formatting rules on a worksheet, optionally intersecting an A1 range.",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[
                document_id(), ("sheet", string("The worksheet to inspect.")),
                ("range", string("Optional A1 range to intersect with the rules.")),
                ("kind", json!({"enum": ["validation", "conditional_formatting"]})),
                ("offset", integer("First matching rule (0-based).")),
                ("limit", integer("Maximum rules per page (default 100, maximum 200).")),
            ], &["document_id", "sheet"]),
            run: list_sheet_rules,
        },
        Tool {
            name: "xlsx_get_formula_trace",
            description: "Trace direct, statically resolvable formula precedents or dependents of one cell across visible worksheets in this workbook.",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[
                document_id(), ("sheet", string("The worksheet containing the target cell.")),
                ("cell", string("One A1 cell address.")),
                ("direction", json!({"enum": ["precedents", "dependents"]})),
                ("offset", integer("First reference on this page (0-based).")),
                ("limit", integer("Maximum references per page (default 100, maximum 200).")),
            ], &["document_id", "sheet", "cell", "direction"]),
            run: trace_formula,
        },
        Tool {
            name: "xlsx_find_machine_readability_issues",
            description: "Find structural review candidates such as merged cells, hidden rows or columns, formulas, and platform-dependent or private-use characters.",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[
                document_id(),
                ("sheet", string("Optional worksheet name. Omit to scan all visible worksheets.")),
                ("offset", integer("First finding to return (0-based).")),
                ("limit", integer("Maximum findings per page (default 100, maximum 200).")),
            ], &["document_id"]),
            run: check_machine_readability,
        },
        Tool {
            name: "xlsx_find_data_quality_issues",
            description: "Scan worksheet text cells for invisible/control characters, whitespace/NFC hygiene issues, variant spelling clusters, and optional format validation (postal, phone, email, corporate-number).",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[
                document_id(),
                ("sheet", string("Optional worksheet name. Omit to scan all visible worksheets.")),
                ("range", string("Optional A1 range (e.g. A1:C100).")),
                ("format_kind", json!({ "enum": ["postal", "phone", "email", "corporate-number"], "description": "Optional format validation kind." })),
                ("limit", integer("Maximum items per section (default 50, maximum 200).")),
            ], &["document_id"]),
            run: check_data_quality,
        },
        Tool {
            name: "xlsx_find_text",
            description: "Find cells by their displayed text and optionally their visible formulas.",
            access: Access::Read,
            returns_content: true,
            schema: &|| object(&[document_id(), ("query", string("The text to find.")), ("sheet", string("Only this sheet.")), ("match_case", boolean("Match upper and lower case (default false).")), ("search_formulas", boolean("Also search visible formulas (default false).")), ("limit", integer("The most cells."))], &["document_id", "query"]),
            run: find_text,
        },
    ]
}

/// The sheets of the open workbook: `(slide index, name, sheet)`.
pub(crate) fn sheets_of(open: &ToolDocument) -> Result<Vec<(usize, String, &Sheet)>, ToolError> {
    if open.kind != Kind::Workbook {
        return Err(ToolError::new("unsupported_operation", "this tool is for an xlsx workbook"));
    }
    Ok(workbook_sheets(open.document.presentation()))
}

pub(crate) fn workbook_sheets(workbook: &Presentation) -> Vec<(usize, String, &Sheet)> {
    workbook.slides.iter().enumerate().filter_map(|(index, slide)| {
        let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(slide)?;
        Some((index, slide.name.clone().unwrap_or_else(|| format!("Sheet{}", index + 1)), &**sheet))
    }).collect()
}

pub(crate) fn workbook_sheet<'a>(
    workbook: &'a Presentation,
    sheets: &'a [(usize, String, &'a Sheet)],
    args: &Value,
    active: Option<SlideId>,
) -> Result<&'a (usize, String, &'a Sheet), ToolError> {
    if let Some(name) = args.opt_str("sheet")? {
        return find_sheet(sheets, name);
    }
    let active = active.ok_or_else(|| ToolError::invalid("sheet is required"))?;
    sheets.iter().find(|(index, _, _)| workbook.slides[*index].id == active)
        .ok_or_else(|| ToolError::new("no_such_sheet", "no active sheet"))
}

pub(crate) fn find_sheet<'a>(sheets: &'a [(usize, String, &'a Sheet)], name: &str) -> Result<&'a (usize, String, &'a Sheet), ToolError> {
    sheets.iter().find(|(_, n, _)| n == name).or_else(|| sheets.iter().find(|(_, n, _)| n.eq_ignore_ascii_case(name))).ok_or_else(|| ToolError::new("no_such_sheet", format!("no sheet named {name}")))
}

fn used_range(sheet: &Sheet) -> Option<CellRange> {
    let mut cells = sheet.cells.iter().filter(|c| !matches!(c.value, CellValue::Empty) || c.formula.is_some());
    let first = cells.next()?;
    let mut r = CellRange { first_row: first.row, first_column: first.column, last_row: first.row, last_column: first.column };
    for c in cells {
        r.first_row = r.first_row.min(c.row);
        r.first_column = r.first_column.min(c.column);
        r.last_row = r.last_row.max(c.row);
        r.last_column = r.last_column.max(c.column);
    }
    Some(r)
}

pub(crate) fn value_json(value: &CellValue) -> Value {
    match value {
        CellValue::Empty => Value::Null,
        CellValue::Number(n) => serde_json::Number::from_f64(*n).map_or(Value::Null, Value::Number),
        CellValue::Text(t) => Value::String(t.clone()),
        CellValue::Bool(b) => Value::Bool(*b),
        CellValue::Error(e) => json!({ "error": format!("{e:?}") }),
    }
}

fn list_sheets(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let open = service.tool_document(args.str_arg("document_id")?)?;
    let visible = sheets_of(open)?;
    let presentation = open.document.presentation();
    let mut sheets: Vec<Value> = Vec::new();
    match presentation.workbook.as_ref() {
        // Every sheet of the workbook in its order, the hidden ones too.
        Some(workbook) if !workbook.sheets.is_empty() => {
            for ws in &workbook.sheets {
                let shown = ws.slide.and_then(|id| visible.iter().find(|(i, _, _)| presentation.slides[*i].id == id)).map(|(_, _, s)| *s);
                let sheet: Option<&Sheet> = shown.or_else(|| ws.hidden.as_deref());
                let state = match ws.state {
                    ibis_doc_model::sheet::SheetState::Visible => "visible",
                    ibis_doc_model::sheet::SheetState::Hidden => "hidden",
                    ibis_doc_model::sheet::SheetState::VeryHidden => "very_hidden",
                };
                sheets.push(json!({
                    "name": ws.name,
                    "state": state,
                    "worksheet": !ws.other,
                    "used_range": sheet.and_then(used_range).map(|r| range_text(&r)),
                    "cells": sheet.map_or(0, |s| s.cells.len()),
                    "protected": sheet.is_some_and(|s| s.protection.is_some()),
                    "allowed": sheet.and_then(|s| s.protection.as_ref()).map(|p| crate::tools_xlsx_set::allowed_json(&p.allowed)),
                }));
            }
        }
        _ => {
            for (_, name, sheet) in &visible {
                sheets.push(json!({ "name": name, "state": "visible", "worksheet": true, "used_range": used_range(sheet).map(|r| range_text(&r)), "cells": sheet.cells.len(), "protected": sheet.protection.is_some() }));
            }
        }
    }
    let structure_locked = presentation.workbook.as_ref().and_then(|w| w.protection.as_ref()).is_some_and(|p| p.lock_structure);
    Ok(json!({ "sheets": sheets, "workbook_protected": structure_locked }))
}

/// Runs of consecutive numbers as `"3:5"`, a single one as `"9"`.
fn spans(numbers: &[u32], name: impl Fn(u32) -> String) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < numbers.len() {
        let mut j = i;
        while j + 1 < numbers.len() && numbers[j + 1] == numbers[j] + 1 {
            j += 1;
        }
        out.push(if i == j { name(numbers[i]) } else { format!("{}:{}", name(numbers[i]), name(numbers[j])) });
        i = j + 1;
    }
    out
}

fn get_used_range(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let name = args.str_arg("sheet")?;
    let open = service.tool_document(args.str_arg("document_id")?)?;
    let sheets = sheets_of(open)?;
    let (_, name, sheet) = find_sheet(&sheets, name)?;
    let hidden_rows: Vec<u32> = (0..sheet.rows.len() as u32).filter(|r| sheet.rows[*r as usize] == 0 || sheet.hidden_rows.contains_key(r)).collect();
    let hidden_columns: Vec<u32> = (0..sheet.columns.len() as u32).filter(|c| sheet.columns[*c as usize] == 0 || sheet.hidden_columns.contains_key(c)).collect();
    Ok(json!({ "sheet": name, "used_range": used_range(sheet).map(|r| range_text(&r)), "hidden_rows": spans(&hidden_rows, |n| (n + 1).to_string()), "hidden_columns": spans(&hidden_columns, column_name) }))
}

fn get_cells(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let context = service.workbook_tool_context();
    let open = workbook_document(service, id)?;
    let workbook = open.document.presentation();
    let range = parse_range(args.str_arg("range")?)?;
    let kind = args.opt_str("kind")?.unwrap_or("value");
    if !matches!(kind, "value" | "formula" | "text" | "format") {
        return Err(ToolError::invalid(format!("kind {kind} is not value, formula, text or format")));
    }
    let sheets = workbook_sheets(workbook);
    let (_, name, sheet) = workbook_sheet(workbook, &sheets, args, context.active_sheet)?;
    let width = (range.last_column - range.first_column + 1) as usize;
    let height = (range.last_row - range.first_row + 1) as usize;
    let offset = args.opt_usize("offset")?.unwrap_or(0);
    if offset > height {
        return Err(ToolError::new("out_of_range", format!("offset {offset} is past the {height} rows")));
    }
    let limit = args.opt_usize("limit")?.unwrap_or((10_000 / width).max(1)).max(1);
    let limit = if let Some(max_cells) = context.max_read_cells {
        if width > max_cells {
            return Err(ToolError::new("out_of_range", format!("range is wider than {max_cells} cells")));
        }
        limit.min(max_cells / width)
    } else {
        limit
    };
    let end = offset.saturating_add(limit).min(height);
    let mut rows: Vec<Vec<Value>> = vec![vec![Value::Null; width]; end - offset];
    let first_row = range.first_row + offset as u32;
    let page = if end == offset {
        &[][..]
    } else {
        sheet.cells_in_rows(first_row, range.first_row + end as u32 - 1)
    };
    for cell in page {
        let (r, c) = (cell.row, cell.column);
        if c < range.first_column || c > range.last_column {
            continue;
        }
        let row = (r - range.first_row) as usize;
        rows[row - offset][(c - range.first_column) as usize] = match kind {
            "formula" => sheet.visible_formula(cell)
                .map_or_else(|| value_json(&cell.value), |f| Value::String(format!("={f}"))),
            "text" => Value::String(cell.text.clone()),
            "format" => crate::tools_xlsx_read::format_json(&sheet.styles.get(cell.style as usize).cloned().unwrap_or_default()),
            _ => value_json(&cell.value),
        };
    }
    let mut result = json!({ "sheet": name, "range": range_text(&range), "kind": kind, "first_row": range.first_row + 1 + offset as u32, "first_column": column_name(range.first_column), "rows": rows });
    if end < height {
        result["next_offset"] = json!(end);
    }
    Ok(result)
}

fn list_sheet_rules(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_doc_model::sheet::CfKind;

    let kind = args.opt_str("kind")?;
    if !matches!(kind, None | Some("validation" | "conditional_formatting")) {
        return Err(ToolError::invalid("kind is validation or conditional_formatting"));
    }
    let target = args.opt_str("range")?.map(parse_range).transpose()?;
    let offset = args.opt_usize("offset")?.unwrap_or(0);
    let limit = args.opt_usize("limit")?.unwrap_or(100).clamp(1, 200);
    let active = service.workbook_tool_context().active_sheet;
    let open = workbook_document(service, args.str_arg("document_id")?)?;
    let workbook = open.document.presentation();
    let sheets = workbook_sheets(workbook);
    let (_, name, sheet) = workbook_sheet(workbook, &sheets, args, active)?;
    let matches_range = |ranges: &[CellRange]| target.is_none_or(|target| ranges.iter().any(|range| {
        range.first_row <= target.last_row && target.first_row <= range.last_row
            && range.first_column <= target.last_column && target.first_column <= range.last_column
    }));

    let validations = sheet.validations.iter().enumerate().filter(|(_, rule)| {
        kind != Some("conditional_formatting") && matches_range(&rule.ranges)
    });
    let formats = sheet.conditional.iter().enumerate().filter(|(_, group)| {
        kind != Some("validation") && matches_range(&group.ranges)
    }).flat_map(|(index, group)| group.rules.iter().enumerate()
        .map(move |(rule_index, rule)| (index, &group.ranges, rule_index, rule)));
    let validation_count = validations.clone().count();
    let count = validation_count + formats.clone().count();
    let rules: Vec<_> = validations.skip(offset).take(limit).map(|(index, rule)| {
        json!({
            "kind": "validation", "index": index,
            "ranges": rule.ranges.iter().map(range_text).collect::<Vec<_>>(),
            "type": rule.kind, "operator": rule.operator,
            "formula1": rule.formula1, "formula2": rule.formula2,
            "allow_blank": rule.allow_blank, "dropdown": rule.dropdown,
            "prompt": rule.prompt, "error": rule.error,
        })
    }).chain(formats.skip(offset.saturating_sub(validation_count)).map(|(index, ranges, rule_index, rule)| {
        let condition = match &rule.kind {
            CfKind::CellIs { operator, formulas } => json!({"type":"cell_is","operator":operator,"formulas":formulas}),
            CfKind::Expression(formula) => json!({"type":"expression","formula":formula}),
            CfKind::TimePeriod { period, formula } => json!({"type":"time_period","period":period,"formula":formula}),
            CfKind::Top10 { rank, percent, bottom } => json!({"type":"top_10","rank":rank,"percent":percent,"bottom":bottom}),
            CfKind::AboveAverage { above, equal, std_dev } => json!({"type":"above_average","above":above,"equal":equal,"std_dev":std_dev}),
            CfKind::Unique => json!({"type":"unique"}),
            CfKind::Duplicate => json!({"type":"duplicate"}),
            CfKind::ColorScale(_) => json!({"type":"color_scale"}),
            CfKind::DataBar { .. } => json!({"type":"data_bar"}),
            CfKind::IconSet { set, .. } => json!({"type":"icon_set","set":set}),
            CfKind::Other => json!({"type":"other"}),
        };
        json!({
            "kind":"conditional_formatting","index":index,"rule_index":rule_index,
            "ranges":ranges.iter().map(range_text).collect::<Vec<_>>(),
            "priority":rule.priority,"stop_if_true":rule.stop,"condition":condition,
        })
    })).take(limit).collect();
    let next = offset.saturating_add(rules.len());
    let mut result = json!({"sheet":name,"count":count,"rules":rules});
    if next < count {
        result["next_offset"] = json!(next);
    }
    Ok(result)
}

fn trace_formula(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_calc::recalc::formula_dependencies;
    use ibis_doc_model::sheet_calc::BookView;

    let address = args.str_arg("cell")?;
    let (row, column) = ibis_calc::formula::parser::parse_cell(address.trim())
        .filter(|cell| cell.row < 1_048_576 && cell.column < 16_384)
        .map(|cell| (cell.row, cell.column))
        .ok_or_else(|| ToolError::invalid("cell must be a single A1 cell address"))?;
    let direction = args.str_arg("direction")?;
    if !matches!(direction, "precedents" | "dependents") {
        return Err(ToolError::invalid("direction is precedents or dependents"));
    }
    let offset = args.opt_usize("offset")?.unwrap_or(0);
    let limit = args.opt_usize("limit")?.unwrap_or(100).clamp(1, 200);
    let active = service.workbook_tool_context().active_sheet;
    let open = workbook_document(service, args.str_arg("document_id")?)?;
    let workbook = open.document.presentation();
    let sheets = workbook_sheets(workbook);
    let (slide, name, sheet) = workbook_sheet(workbook, &sheets, args, active)?;
    let book = BookView::new(workbook);
    let target = book.index_of_slide(workbook.slides[*slide].id)
        .ok_or_else(|| ToolError::invalid("the target sheet is unavailable"))?;
    let visible: Vec<_> = sheets.iter().filter_map(|(slide, name, sheet)| {
        Some((book.index_of_slide(workbook.slides[*slide].id)?, name, sheet))
    }).collect();
    let mut references = Vec::new();
    let mut count = 0;
    let mut push = |sheet: &str, range: CellRange| {
        if count >= offset && references.len() < limit {
            references.push(json!({"sheet": sheet, "range": range_text(&range)}));
        }
        count += 1;
    };
    let mut volatile = false;
    let mut unresolved = false;
    if direction == "precedents" {
        let mut seen = std::collections::HashSet::new();
        if let Some(formula) = sheet.cell(row, column).and_then(|cell| sheet.visible_formula(cell)) {
            if let Some(found) = formula_dependencies(&book, (target, row, column), formula) {
                volatile = found.volatile;
                for (first, last, r0, c0, r1, c1) in found.areas {
                    for &(index, name, _) in &visible {
                        if (first..=last).contains(&index) && seen.insert((index, r0, c0, r1, c1)) {
                            push(name, CellRange { first_row: r0.min(r1), last_row: r0.max(r1), first_column: c0.min(c1), last_column: c0.max(c1) });
                        }
                    }
                }
            } else {
                unresolved = true;
            }
        }
    } else {
        for (index, name, sheet) in visible {
            for cell in &sheet.cells {
                let Some(formula) = sheet.visible_formula(cell) else { continue };
                let Some(found) = formula_dependencies(&book, (index, cell.row, cell.column), formula) else { continue };
                if found.areas.iter().any(|&(first, last, r0, c0, r1, c1)| {
                    (first..=last).contains(&target)
                        && (r0.min(r1)..=r0.max(r1)).contains(&row)
                        && (c0.min(c1)..=c0.max(c1)).contains(&column)
                }) {
                    push(name, CellRange { first_row: cell.row, last_row: cell.row, first_column: cell.column, last_column: cell.column });
                }
            }
        }
    }
    let next = offset.saturating_add(references.len());
    let mut result = json!({
        "sheet": name, "cell": ibis_doc_model::sheet::cell_name(column, row),
        "direction": direction, "count": count, "references": references,
    });
    if direction == "precedents" {
        result["volatile"] = json!(volatile);
        result["unresolved"] = json!(unresolved);
    }
    if next < count {
        result["next_offset"] = json!(next);
    }
    Ok(result)
}

fn check_machine_readability(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_doc_model::machine_readability::{CandidateKind, candidates};

    let name = args.opt_str("sheet")?;
    let offset = args.opt_usize("offset")?.unwrap_or(0);
    let limit = args.opt_usize("limit")?.unwrap_or(100).clamp(1, 200);
    let open = workbook_document(service, args.str_arg("document_id")?)?;
    let sheets = sheets_of(open)?;
    let selected = match name {
        Some(name) => std::slice::from_ref(find_sheet(&sheets, name)?),
        None => sheets.as_slice(),
    };
    let mut findings = Vec::new();
    let mut count = 0;
    for (_, name, sheet) in selected {
        for candidate in candidates(sheet) {
            if count >= offset && findings.len() < limit {
                let kind = match candidate.kind {
                    CandidateKind::MergedCells => "merged_cells",
                    CandidateKind::HiddenRow => "hidden_row",
                    CandidateKind::HiddenColumn => "hidden_column",
                    CandidateKind::Formula => "formula",
                    CandidateKind::PlatformDependentCharacters => "platform_dependent_characters",
                    CandidateKind::PrivateUseCharacters => "private_use_characters",
                };
                findings.push(json!({
                    "sheet": name,
                    "kind": kind,
                    "location": ibis_doc_model::ai_sheet::format_range(&candidate.range),
                }));
            }
            count += 1;
        }
    }
    let next = offset.saturating_add(findings.len());
    let mut result = json!({ "count": count, "findings": findings });
    if next < count {
        result["next_offset"] = json!(next);
    }
    Ok(result)
}

fn find_text(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let query = args.str_arg("query")?;
    if query.is_empty() {
        return Err(ToolError::invalid("query is empty"));
    }
    let only = args.opt_str("sheet")?;
    let match_case = args.opt_bool("match_case")?.unwrap_or(false);
    let search_formulas = args.opt_bool("search_formulas")?.unwrap_or(false);
    let limit = args.opt_usize("limit")?.unwrap_or(100).max(1);
    let limit = limit.min(service.workbook_tool_context().max_read_cells.unwrap_or(usize::MAX));
    let open = service.tool_document(args.str_arg("document_id")?)?;
    let sheets = sheets_of(open)?;
    let fold = |s: &str| if match_case { s.to_string() } else { s.to_lowercase() };
    let needle = fold(query);
    let mut found = Vec::new();
    'outer: for (_, name, sheet) in &sheets {
        if only.is_some_and(|o| !o.eq_ignore_ascii_case(name)) {
            continue;
        }
        for cell in sheet.cells.iter() {
            let formula = search_formulas.then(|| sheet.visible_formula(cell)).flatten();
            if fold(&cell.text).contains(&needle) || formula.is_some_and(|formula| fold(formula).contains(&needle)) {
                let mut result = json!({ "sheet": name, "cell": format!("{}{}", column_name(cell.column), cell.row + 1), "text": cell.text });
                if search_formulas {
                    result["formula"] = formula.map(|text| format!("={text}")).into();
                }
                found.push(result);
                if found.len() >= limit {
                    break 'outer;
                }
            }
        }
    }
    Ok(json!({ "matches": found }))
}

// ---- edits ----

use ibis_doc_model::sheet::{CellAlign, CellVerticalAlign, ThemeColor, Validation};
use ibis_doc_model::sheet_command::{Axis, CellEdit, CellInput, SheetCommand, SortBy, StyleChange};
use ibis_doc_model::{Command, SlideId};

use crate::edit::{ColorArg, FontArg, edited, execute, only_known, parse_bool, parse_color, parse_font, parse_size};
use crate::tools_docx::{color_schema, font_schema};

pub(crate) fn edit_tools() -> Vec<Tool> {
    vec![
        crate::tools_query_reports::SET_QUERY_REPORT_CHECKS,
        crate::tools_query_reports::SET_QUERY_REPORT_COMPARISON,
        SET_CELLS, CLEAR_CELLS, SET_FORMAT, crate::tools_chart::tool(), crate::tools_pivot::CREATE_PIVOT, crate::tools_pivot::REFRESH_PIVOT,
        Tool {
            name: "xlsx_set_range_validation",
            description: "Set an input validation rule for an A1 range, replacing existing validation only in that range.",
            access: Access::Edit,
            returns_content: false,
            schema: &|| object(&[
                document_id(), ("sheet", string("The worksheet to edit.")),
                ("range", string("The A1 range to validate.")),
                ("type", json!({"enum": ["list", "whole", "decimal", "custom"]})),
                ("formula1", string("List source (quoted comma-separated choices, a same-sheet range, or a defined name), lower numeric bound, or custom formula. Relative references are based on the range's top-left cell.")),
                ("formula2", string("Upper bound, required for whole and decimal rules.")),
                ("allow_blank", boolean("Allow blank cells (default true).")),
            ], &["document_id", "sheet", "range", "type", "formula1"]),
            run: set_validation,
        },
        Tool {
            name: "xlsx_clear_validation",
            description: "Remove input validation from an A1 range, preserving cells and rules outside that range.",
            access: Access::Edit,
            returns_content: false,
            schema: &|| object(&[
                document_id(), ("sheet", string("The worksheet to edit.")),
                ("range", string("The A1 range to remove validation from.")),
            ], &["document_id", "sheet", "range"]),
            run: clear_validation,
        },
        Tool {
            name: "xlsx_clear_cells",
            description: "Clear contents, formats, or both from an A1 range.",
            access: Access::Edit,
            returns_content: false,
            schema: &|| object(&[document_id(), ("sheet", string("The sheet's name.")), ("range", string("A1 range.")), ("what", json!({ "enum": ["contents", "formats", "all"] }))], &["document_id", "sheet", "range", "what"]),
            run: clear_cells,
        },
        Tool {
            name: "xlsx_set_format",
            description: "Set the format of a range: bold, italic, underline, strike, size (pt), color, font, fill, number_format (Excel's format code; a format of numbers makes numbers of the numbers held as text, except those with a leading zero, 16 digits or more, or an exponent), horizontal_alignment, vertical_alignment, wrap_text, indent, text_rotation, shrink_to_fit, locked, hidden (formula hidden when the sheet is protected), style (a cell style from xlsx_list_cell_styles, applied first). Borders: xlsx_set_borders. What is not given is not changed; null takes a format back to the Normal style's.",
            access: Access::Edit,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        document_id(),
                        ("sheet", string("The sheet's name.")),
                        ("range", string("A1 range.")),
                        ("bold", boolean("Bold.")),
                        ("italic", boolean("Italic.")),
                        ("underline", json!({ "description": "true (single), false, or \"none\", \"single\", \"double\".", "oneOf": [{ "type": "boolean" }, { "enum": ["none", "single", "double"] }] })),
                        ("size", json!({ "type": "number", "description": "Points, 1 to 409.5 in steps of 0.5." })),
                        ("color", color_schema()),
                        ("font", font_schema()),
                        ("fill", color_schema()),
                        ("number_format", string("Excel's number format code, e.g. 0.00 or yyyy/m/d.")),
                        ("horizontal_alignment", json!({ "enum": ["general", "left", "center", "right", "justify"] })),
                        ("vertical_alignment", json!({ "enum": ["top", "center", "bottom", "justify"] })),
                        ("wrap_text", boolean("Wrap the text in the cell.")),
                        ("strike", boolean("Strike through.")),
                        ("indent", json!({ "type": "integer", "minimum": 0, "maximum": 15, "description": "Indent level." })),
                        ("text_rotation", json!({ "description": "Degrees from -90 (down) to 90 (up), or \"vertical\" (stacked letters).", "oneOf": [{ "type": "integer", "minimum": -90, "maximum": 90 }, { "enum": ["vertical"] }] })),
                        ("shrink_to_fit", boolean("Shrink the text to fit the cell's width.")),
                        ("locked", boolean("Locked while the sheet is protected.")),
                        ("hidden", boolean("The formula is hidden while the sheet is protected.")),
                        ("style", string("The name of a cell style (xlsx_list_cell_styles).")),
                    ],
                    &["document_id", "sheet", "range"],
                )
            },
            run: set_format,
        },
        Tool {
            name: "xlsx_add_sheet",
            description: "Add a sheet (at the end, or at index, 0-based).",
            access: Access::Edit,
            returns_content: false,
            schema: &|| object(&[document_id(), ("name", string("The new sheet's name.")), ("index", integer("Where it goes (0-based)."))], &["document_id", "name"]),
            run: add_sheet,
        },
        Tool { name: "xlsx_delete_sheet", description: "Delete a sheet (not the last one).", access: Access::Edit, returns_content: false, schema: &|| object(&[document_id(), ("sheet", string("The sheet's name."))], &["document_id", "sheet"]), run: delete_sheet },
        Tool { name: "xlsx_rename_sheet", description: "Rename a sheet.", access: Access::Edit, returns_content: false, schema: &|| object(&[document_id(), ("sheet", string("The sheet's name.")), ("name", string("The new name."))], &["document_id", "sheet", "name"]), run: rename_sheet },
        Tool { name: "xlsx_move_sheet", description: "Move a sheet to index (0-based).", access: Access::Edit, returns_content: false, schema: &|| object(&[document_id(), ("sheet", string("The sheet's name.")), ("index", integer("The new place (0-based)."))], &["document_id", "sheet", "index"]), run: move_sheet },
        Tool { name: "xlsx_insert_rows", description: "Insert rows before row `at` (from 1); what is below moves down and the formulas follow.", access: Access::Edit, returns_content: false, schema: &|| structure_schema(true), run: insert_rows },
        Tool { name: "xlsx_insert_columns", description: "Insert columns before column `at` (a letter such as C, or a number from 1); what is on the right moves right and the formulas follow.", access: Access::Edit, returns_content: false, schema: &|| structure_schema(false), run: insert_columns },
        Tool { name: "xlsx_delete_rows", description: "Delete rows from row `at` (from 1); what is below moves up and the formulas follow.", access: Access::Edit, returns_content: false, schema: &|| structure_schema(true), run: delete_rows },
        Tool { name: "xlsx_delete_columns", description: "Delete columns from column `at` (a letter such as C, or a number from 1); what is on the right moves left and the formulas follow.", access: Access::Edit, returns_content: false, schema: &|| structure_schema(false), run: delete_columns },
        Tool {
            name: "xlsx_set_size",
            description: "Set the width of columns or the height of rows, in points (0 hides them).",
            access: Access::Edit,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        document_id(),
                        ("sheet", string("The sheet's name.")),
                        ("axis", json!({ "enum": ["column", "row"] })),
                        ("at", json!({ "description": "The first column (a letter such as C, or a number from 1) or row (from 1).", "type": ["string", "integer"] })),
                        ("count", json!({ "type": "integer", "minimum": 1, "description": "How many (default 1)." })),
                        ("size", json!({ "type": "number", "minimum": 0, "maximum": 1790, "description": "Points; 0 hides." })),
                    ],
                    &["document_id", "sheet", "axis", "at", "size"],
                )
            },
            run: set_size,
        },
        Tool { name: "xlsx_merge_cells", description: "Merge the cells of a range into one (the other cells' values are emptied); center puts the text in the middle.", access: Access::Edit, returns_content: false, schema: &|| object(&[document_id(), ("sheet", string("The sheet's name.")), ("range", string("A1 range of at least two cells.")), ("center", boolean("Centre the text (default false)."))], &["document_id", "sheet", "range"]), run: merge_cells },
        Tool { name: "xlsx_unmerge_cells", description: "Split the merged cells of a range.", access: Access::Edit, returns_content: false, schema: &|| object(&[document_id(), ("sheet", string("The sheet's name.")), ("range", string("A1 range."))], &["document_id", "sheet", "range"]), run: unmerge_cells },
        Tool {
            name: "xlsx_sort_range",
            description: "Sort the rows of a range by keys (column and order, the first is the main key). The formulas that point at the moved rows follow.",
            access: Access::Edit,
            returns_content: false,
            schema: &|| {
                object(
                    &[
                        document_id(),
                        ("sheet", string("The sheet's name.")),
                        ("range", string("A1 range of the rows to sort.")),
                        ("keys", json!({ "type": "array", "minItems": 1, "items": { "type": "object", "properties": { "column": { "description": "A column inside the range: a letter such as C, or a number from 1.", "type": ["string", "integer"] }, "order": { "enum": ["ascending", "descending"] } }, "required": ["column"] } })),
                        ("has_header", boolean("The range's first row is a heading and stays (default false).")),
                        ("match_case", boolean("Upper and lower case differ (default false).")),
                    ],
                    &["document_id", "sheet", "range", "keys"],
                )
            },
            run: sort_range,
        },
        Tool { name: "xlsx_calculate_workbook", description: "Calculate every formula of the workbook now.", access: Access::Edit, returns_content: false, schema: &|| object(&[document_id()], &["document_id"]), run: calculate_workbook },
    ]
}

pub(crate) fn sheet_id(open: &ToolDocument, name: &str) -> Result<(SlideId, String), ToolError> {
    let sheets = sheets_of(open)?;
    let (index, name, _) = find_sheet(&sheets, name)?;
    Ok((open.document.presentation().slides[*index].id, name.clone()))
}

pub(crate) fn sheet_edit(service: &mut Service, id: &str, commands: Vec<SheetCommand>, extra: Value) -> Result<Value, ToolError> {
    let open = service.tool_document(id)?;
    execute(open, commands.into_iter().map(Command::Sheet).collect())?;
    Ok(edited(id, open, extra, Vec::new()))
}

fn set_validation(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_calc::formula::{Expr, parse};

    let kind = args.str_arg("type")?;
    let numeric = matches!(kind, "whole" | "decimal");
    if !numeric && !matches!(kind, "list" | "custom") {
        return Err(ToolError::invalid("type is list, whole, decimal or custom"));
    }
    let formula = |name| -> Result<_, ToolError> {
        let text = args.str_arg(name)?.trim();
        let text = text.strip_prefix('=').unwrap_or(text).trim();
        let parsed = parse(text).map_err(|_| ToolError::invalid(format!("{name} is not a valid formula")))?;
        Ok((text.to_owned(), parsed))
    };
    let (formula1, first) = formula("formula1")?;
    if kind == "list" {
        match first {
            Expr::Text(items) if !items.trim().is_empty() && items.encode_utf16().count() <= 255 => {}
            Expr::Ref(reference) if reference.sheet.is_none() => {}
            Expr::Name { sheet: None, .. } => {}
            _ => return Err(ToolError::invalid("a list source must be quoted choices (1–255 characters), a same-sheet range or a defined name")),
        }
    }
    let formula2 = if numeric {
        Some(formula("formula2")?.0)
    } else {
        if args.opt_str("formula2")?.is_some() {
            return Err(ToolError::invalid("formula2 is only used for whole and decimal rules"));
        }
        None
    };
    let rule = Validation {
        kind: kind.into(),
        operator: "between".into(),
        formula1: Some(formula1),
        formula2,
        allow_blank: args.opt_bool("allow_blank")?.unwrap_or(true),
        dropdown: kind == "list",
        error: Some(("stop".into(), String::new(), String::new())),
        ..Default::default()
    };
    edit_validation(service, args, Some(rule))
}

fn clear_validation(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    edit_validation(service, args, None)
}

fn edit_validation(service: &mut Service, args: &Value, rule: Option<Validation>) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let range = parse_range(args.str_arg("range")?)?;
    let active = service.workbook_tool_context().active_sheet;
    let open = workbook_document(service, id)?;
    let workbook = open.document.presentation();
    let sheets = workbook_sheets(workbook);
    let (index, name, _) = workbook_sheet(workbook, &sheets, args, active)?;
    let sheet = workbook.slides[*index].id;
    let result = json!({"sheet": name, "range": range_text(&range)});
    let command = SheetCommand::SetValidation { sheet, ranges: vec![range], rule };
    sheet_edit(service, id, vec![command], result)
}

pub(crate) fn input_of(value: &Value) -> Result<CellInput, ToolError> {
    Ok(match value {
        Value::Null => CellInput::Clear,
        Value::Bool(b) => CellInput::Value(CellValue::Bool(*b)),
        Value::Number(n) => CellInput::Value(CellValue::Number(n.as_f64().ok_or_else(|| ToolError::invalid("a number is out of range"))?)),
        Value::String(s) => match ibis_calc::input::parse_program_text(s) {
            ibis_calc::input::Typed::Formula(formula) => CellInput::Formula(formula),
            ibis_calc::input::Typed::Value(value, _) => CellInput::Value(value),
        },
        _ => return Err(ToolError::invalid("a cell is a number, a string, true/false or null")),
    })
}

fn set_cells(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let range_arg = args.str_arg("range")?;
    let range = parse_range(range_arg)?;
    let rows = (range.last_row - range.first_row + 1) as usize;
    let columns = (range.last_column - range.first_column + 1) as usize;
    // The limit is checked from the range, before any cell is made (a range of a million rows with one value would otherwise be
    // expanded first).
    let count = rows.saturating_mul(columns);
    if count > 100_000 {
        return Err(ToolError::new("out_of_range", "more than 100000 cells in one call"));
    }
    let values = args.get("values").ok_or_else(|| ToolError::invalid("values is required"))?;
    let open = service.tool_document(id)?;
    let (sheet, _) = sheet_id(open, args.str_arg("sheet")?)?;
    let mut edits = Vec::with_capacity(count);
    match values {
        Value::Array(grid) => {
            if grid.len() != rows {
                return Err(ToolError::new("out_of_range", format!("the range {range_arg} is {rows} rows by {columns} columns; values is {} rows", grid.len())));
            }
            for (r, row) in grid.iter().enumerate() {
                let row = row.as_array().ok_or_else(|| ToolError::invalid("values is rows (arrays) of cells"))?;
                if row.len() != columns {
                    return Err(ToolError::new("out_of_range", format!("row {} must have {columns} cells", r + 1)));
                }
                for (c, value) in row.iter().enumerate() {
                    edits.push(CellEdit { row: range.first_row + r as u32, column: range.first_column + c as u32, input: input_of(value)? });
                }
            }
        }
        single => {
            let input = input_of(single)?;
            for row in range.first_row..=range.last_row {
                for column in range.first_column..=range.last_column {
                    edits.push(CellEdit { row, column, input: input.clone() });
                }
            }
        }
    }
    sheet_edit(service, id, vec![SheetCommand::SetCells { sheet, edits }], json!({ "cells": count }))
}

fn clear_cells(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let context = service.workbook_tool_context();
    let open = workbook_document(service, id)?;
    let workbook = open.document.presentation();
    let range = parse_range(args.str_arg("range")?)?;
    let what = args.str_arg("what")?;
    if !matches!(what, "contents" | "formats" | "all") {
        return Err(ToolError::invalid("what is contents, formats or all"));
    }
    if what != "formats"
        && let Some(max_cells) = context.max_clear_contents_cells
    {
        let rows = (range.last_row - range.first_row + 1) as usize;
        let columns = (range.last_column - range.first_column + 1) as usize;
        if rows.saturating_mul(columns) > max_cells {
            return Err(ToolError::new("out_of_range", format!("cannot clear contents of more than {max_cells} cells at once")));
        }
    }
    let sheets = workbook_sheets(workbook);
    let (index, _, current_sheet) = workbook_sheet(workbook, &sheets, args, context.active_sheet)?;
    let sheet = workbook.slides[*index].id;
    let mut commands = Vec::new();
    if what != "formats" {
        let mut edits = Vec::new();
        for cell in current_sheet.cells_in_rows(range.first_row, range.last_row) {
            if (range.first_column..=range.last_column).contains(&cell.column) {
                edits.push(CellEdit { row: cell.row, column: cell.column, input: CellInput::Clear });
            }
        }
        if !edits.is_empty() {
            commands.push(SheetCommand::SetCells { sheet, edits });
        }
    }
    if what != "contents" {
        commands.push(SheetCommand::ClearFormats { sheet, ranges: vec![range] });
    }
    if commands.is_empty() {
        return Ok(edited(id, open, json!({ "cleared": 0 }), Vec::new()));
    }
    execute(open, commands.into_iter().map(Command::Sheet).collect())?;
    Ok(edited(id, open, json!({}), Vec::new()))
}

pub(crate) fn theme_of(name: &str) -> Result<u8, ToolError> {
    // SpreadsheetML's order: 0 lt1, 1 dk1, 2 lt2, 3 dk2, 4-9 accent1-6, 10 hlink, 11 folHlink.
    Ok(match name {
        "background1" => 0,
        "text1" => 1,
        "background2" => 2,
        "text2" => 3,
        "accent1" => 4,
        "accent2" => 5,
        "accent3" => 6,
        "accent4" => 7,
        "accent5" => 8,
        "accent6" => 9,
        "hyperlink" => 10,
        "followed_hyperlink" => 11,
        _ => return Err(ToolError::invalid(format!("{name} is not a theme colour"))),
    })
}

/// The workbook's Normal style: what a cell goes back to when a format is taken away (`null`, design 6.6).
pub(crate) fn normal_style(open: &ToolDocument) -> ibis_doc_model::CellStyle {
    open.document.presentation().workbook.as_ref().and_then(|w| w.default_style.clone()).unwrap_or_default()
}

pub(crate) fn color_change(open: &ToolDocument, arg: ColorArg, fill: bool) -> Result<StyleChange, ToolError> {
    let workbook = open.document.presentation();
    Ok(match arg {
        ColorArg::Rgb(rgb) => {
            if fill {
                StyleChange::Fill(Some(rgb))
            } else {
                StyleChange::Color(rgb)
            }
        }
        ColorArg::Inherit => {
            // No fill; the text in the Normal style's colour.
            let normal = normal_style(open);
            match (fill, normal.color_theme) {
                (true, _) => StyleChange::Fill(None),
                (false, Some(theme)) => StyleChange::ColorTheme(normal.color, theme),
                (false, None) => StyleChange::Color(normal.color),
            }
        }
        ColorArg::Theme { name, brightness } => {
            // The tint is in millionths (800000: 80 % lighter, -250000: 25 % darker).
            let theme = ThemeColor { index: theme_of(&name)?, tint: (brightness * 1_000_000.0).round() as i32 };
            let rgb = theme.resolve(&workbook.theme_colors).unwrap_or(ibis_doc_model::Rgb::BLACK);
            if fill {
                StyleChange::FillTheme(rgb, theme)
            } else {
                StyleChange::ColorTheme(rgb, theme)
            }
        }
    })
}

fn set_format(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    only_known(args, &["document_id", "sheet", "range", "bold", "italic", "underline", "size", "color", "font", "fill", "number_format", "horizontal_alignment", "vertical_alignment", "wrap_text", "strike", "indent", "text_rotation", "shrink_to_fit", "locked", "hidden", "style", "border"])?;
    let id = args.str_arg("document_id")?;
    let context = service.workbook_tool_context();
    let open = workbook_document(service, id)?;
    let workbook = open.document.presentation();
    let range = parse_range(args.str_arg("range")?)?;
    let sheets = workbook_sheets(workbook);
    let (index, _, _) = workbook_sheet(workbook, &sheets, args, context.active_sheet)?;
    let sheet = workbook.slides[*index].id;
    let normal = normal_style(open);
    let theme_fonts = workbook.workbook.as_ref().and_then(|w| w.theme_fonts.clone());
    let mut changes = Vec::new();
    let mut warnings = Vec::new();
    // A named cell style first; what is given beside it wins.
    if let Some(v) = args.get("style") {
        let name = v.as_str().ok_or_else(|| ToolError::invalid("style is the name of a cell style"))?;
        let found = open.document.presentation().workbook.as_ref().and_then(|w| w.custom_cell_styles.iter().find(|s| s.name.eq_ignore_ascii_case(name)).cloned());
        let style = found.ok_or_else(|| ToolError::invalid(format!("no cell style named {name} (xlsx_list_cell_styles)")))?;
        changes.extend(style.to_style_changes());
    }
    // `null` takes a format back to the Normal style's.
    for (key, make, base) in [("bold", StyleChange::Bold as fn(bool) -> StyleChange, normal.bold), ("italic", StyleChange::Italic, normal.italic), ("underline", StyleChange::Underline, normal.underline != ibis_doc_model::CellUnderline::None), ("wrap_text", StyleChange::WrapText, normal.wrap), ("strike", StyleChange::Strikethrough, normal.strike), ("shrink_to_fit", StyleChange::ShrinkToFit, normal.shrink)] {
        if let Some(v) = args.get(key) {
            changes.push(match v {
                Value::Null => make(base),
                Value::String(s) if key == "underline" && matches!(s.as_str(), "none" | "single" | "double") => StyleChange::UnderlineKind(ibis_doc_model::CellUnderline::from_ooxml(s)),
                v => make(parse_bool(key, v)?),
            });
        }
    }
    if let Some(v) = args.get("locked") {
        changes.push(StyleChange::Locked(match v { Value::Null => !normal.unlocked, v => parse_bool("locked", v)? }));
    }
    if let Some(v) = args.get("hidden") {
        changes.push(StyleChange::FormulaHidden(match v { Value::Null => normal.formula_hidden, v => parse_bool("hidden", v)? }));
    }
    if let Some(v) = args.get("indent") {
        changes.push(StyleChange::IndentLevel(match v {
            Value::Null => normal.indent,
            v => v.as_u64().filter(|n| *n <= 15).ok_or_else(|| ToolError::invalid("indent is a level from 0 to 15"))? as u32,
        }));
    }
    if let Some(v) = args.get("text_rotation") {
        changes.push(StyleChange::Rotation(match v {
            Value::Null => normal.rotation,
            Value::String(s) if s == "vertical" => 255,
            // Excel's degrees (up positive); the model's 0-180 has 90 up and 180 down.
            v => match v.as_i64().filter(|n| (-90..=90).contains(n)) {
                Some(n) if n >= 0 => n as u8,
                Some(n) => (90 - n) as u8,
                None => return Err(ToolError::invalid("text_rotation is -90 to 90 degrees or \"vertical\"")),
            },
        }));
    }
    if let Some(v) = args.get("size") {
        changes.push(match v {
            Value::Null => StyleChange::FontSize(normal.font_size),
            v => StyleChange::FontSize(parse_size("size", v)?),
        });
    }
    if let Some(v) = args.get("color") {
        changes.push(color_change(open, parse_color("color", v)?, false)?);
    }
    if let Some(v) = args.get("fill") {
        changes.push(color_change(open, parse_color("fill", v)?, true)?);
    }
    if let Some(v) = args.get("font") {
        match parse_font("font", v)? {
            FontArg::All(name) => changes.push(StyleChange::Font(Some(name))),
            FontArg::Split { latin, east_asian, .. } => match latin.or(east_asian) {
                Some(name) => changes.push(StyleChange::Font(Some(name))),
                None => return Err(ToolError::invalid("font has no typeface")),
            },
            FontArg::Inherit => changes.push(StyleChange::Font(normal.font.clone())),
            FontArg::Theme { major } => {
                // A cell keeps the typeface's name, not a reference to the theme: the theme's typeface now is written.
                let fonts = theme_fonts.clone().ok_or_else(|| ToolError::new("unsupported_operation", "this workbook has no theme typefaces"))?;
                let set = if major { fonts.major } else { fonts.minor };
                let name = set.latin.or(set.east_asian).ok_or_else(|| ToolError::new("unsupported_operation", "the theme has no typeface of that kind"))?;
                warnings.push(json!({ "code": "theme_font_resolved", "message": format!("the {} theme typeface was written as {name}; the cells do not follow a later change of the theme", if major { "heading" } else { "body" }) }));
                changes.push(StyleChange::Font(Some(name)));
            }
        }
    }
    if let Some(v) = args.get("number_format") {
        changes.push(StyleChange::NumberFormat(v.as_str().filter(|s| !s.is_empty()).ok_or_else(|| ToolError::invalid("number_format is a format code"))?.to_string()));
    }
    if let Some(v) = args.get("horizontal_alignment") {
        changes.push(StyleChange::HorizontalAlignment(match v.as_str() {
            Some("general") => CellAlign::General,
            Some("left") => CellAlign::Left,
            Some("center") => CellAlign::Center,
            Some("right") => CellAlign::Right,
            Some("justify") => CellAlign::Justify,
            _ => return Err(ToolError::invalid("horizontal_alignment is general, left, center, right or justify")),
        }));
    }
    if let Some(v) = args.get("vertical_alignment") {
        changes.push(StyleChange::VerticalAlignment(match v.as_str() {
            Some("top") => CellVerticalAlign::Top,
            Some("center") => CellVerticalAlign::Center,
            Some("bottom") => CellVerticalAlign::Bottom,
            Some("justify") => CellVerticalAlign::Justify,
            _ => return Err(ToolError::invalid("vertical_alignment is top, center, bottom or justify")),
        }));
    }
    let before = sheets_of(open)?
        .into_iter()
        .find(|(i, _, _)| open.model.document.presentation().slides[*i].id == sheet)
        .and_then(|(_, _, s)| ibis_doc_model::number_text::before_format(s, sheet, &[range], &changes));
    let mut commands: Vec<Command> = before
        .into_iter()
        .map(Command::Sheet)
        .chain(changes.into_iter().map(|change| Command::Sheet(SheetCommand::SetFormat {
            sheet, ranges: vec![range], change,
        })))
        .collect();
    if let Some(border) = args.get("border") {
        use ibis_doc_model::ai_sheet::{AiBorderStyle, build_border_commands};
        let border = match border.as_str() {
            Some("all") => AiBorderStyle::All,
            Some("outline") => AiBorderStyle::Outline,
            Some("bottom") => AiBorderStyle::Bottom,
            Some("none") => AiBorderStyle::None,
            _ => return Err(ToolError::invalid("border is all, outline, bottom or none")),
        };
        commands.extend(build_border_commands(sheet, range, border));
    }
    if commands.is_empty() {
        return Err(ToolError::invalid("no format is given"));
    }
    execute(open, commands)?;
    Ok(edited(id, open, json!({}), warnings))
}

fn add_sheet(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let name = args.str_arg("name")?.trim().to_string();
    if name.is_empty() || name.chars().count() > 31 || name.contains(['\\', '/', '?', '*', '[', ']', ':']) {
        return Err(ToolError::invalid("a sheet's name is 1 to 31 characters, without \\ / ? * [ ] :"));
    }
    let open = service.tool_document(id)?;
    let count = sheets_of(open)?.len();
    if sheets_of(open)?.iter().any(|(_, n, _)| n.eq_ignore_ascii_case(&name)) {
        return Err(ToolError::invalid(format!("a sheet named {name} is there already")));
    }
    let index = args.opt_usize("index")?.unwrap_or(count);
    if index > count {
        return Err(ToolError::new("out_of_range", format!("index {index}; the workbook has {count} sheets")));
    }
    let (slide, shape) = {
        let ids = open.document.ids();
        (ids.new_slide_id(), ids.new_shape_id())
    };
    sheet_edit(service, id, vec![SheetCommand::AddSheet { index, name: name.clone(), sheet: slide, shape }], json!({ "sheet": name, "index": index }))
}

fn delete_sheet(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let active = service.workbook_tool_context().active_sheet;
    let open = workbook_document(service, id)?;
    let workbook = open.document.presentation();
    let sheets = workbook_sheets(workbook);
    let (index, name, _) = workbook_sheet(workbook, &sheets, args, active)?;
    let sheet = workbook.slides[*index].id;
    if sheets.len() <= 1 {
        return Err(ToolError::new("unsupported_operation", "the last sheet cannot be deleted"));
    }
    let result = json!({ "deleted": name });
    execute(open, vec![Command::Sheet(SheetCommand::DeleteSheet { sheet })])?;
    Ok(edited(id, open, result, Vec::new()))
}

fn rename_sheet(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let new_name = args.str_arg("name")?.trim().to_string();
    if new_name.is_empty() || new_name.chars().count() > 31 || new_name.contains(['\\', '/', '?', '*', '[', ']', ':']) {
        return Err(ToolError::invalid("a sheet's name is 1 to 31 characters, without \\ / ? * [ ] :"));
    }
    let active = service.workbook_tool_context().active_sheet;
    let open = workbook_document(service, id)?;
    let workbook = open.document.presentation();
    let sheets = workbook_sheets(workbook);
    let (index, old, _) = workbook_sheet(workbook, &sheets, args, active)?;
    let sheet = workbook.slides[*index].id;
    if !old.eq_ignore_ascii_case(&new_name) && sheets.iter().any(|(_, n, _)| n.eq_ignore_ascii_case(&new_name)) {
        return Err(ToolError::invalid(format!("a sheet named {new_name} is there already")));
    }
    sheet_edit(service, id, vec![SheetCommand::RenameSheet { sheet, name: new_name.clone() }], json!({ "sheet": new_name }))
}

fn calculate_workbook(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let open = service.tool_document(id)?;
    sheets_of(open)?;
    sheet_edit(service, id, vec![SheetCommand::CalculateNow], json!({}))
}

const SET_CELLS: Tool = Tool {
    name: "xlsx_set_cells",
    description: "Put values in a range: rows of numbers, strings, true/false or null (clears the cell). A string starting with = followed by formula text is a formula. A single value fills the whole range; otherwise the rows must be as large as the range. What depends on them is calculated again.",
    access: Access::Edit,
    returns_content: false,
    schema: &|| {
        object(
            &[document_id(), ("sheet", string("The sheet's name.")), ("range", string("A1 range; its first cell is where the values start.")), ("values", json!({ "description": "A value, or rows of values.", "oneOf": [{ "type": "array", "items": { "type": "array" } }, { "type": ["string", "number", "boolean", "null"] }] }))],
            &["document_id", "sheet", "range", "values"],
        )
    },
    run: set_cells,
};

const CLEAR_CELLS: Tool = Tool {
    name: "xlsx_clear_cells",
    description: "Clear what is in a range: contents, formats, or all.",
    access: Access::Edit,
    returns_content: false,
    schema: &|| object(&[document_id(), ("sheet", string("The sheet's name.")), ("range", string("A1 range.")), ("what", json!({ "enum": ["contents", "formats", "all"] }))], &["document_id", "sheet", "range", "what"]),
    run: clear_cells,
};

fn resettable(schema: Value) -> Value {
    json!({ "anyOf": [schema, { "type": "null" }] })
}

const SET_FORMAT: Tool = Tool {
    name: "xlsx_set_format",
    description: "Set the format of a range: bold, italic, underline, size (pt), color, font, fill, number_format (Excel's format code), horizontal_alignment, vertical_alignment, wrap_text, border. What is not given is not changed.",
    access: Access::Edit,
    returns_content: false,
    schema: &|| {
        object(
            &[
                document_id(),
                ("sheet", string("The sheet's name.")),
                ("range", string("A1 range.")),
                ("bold", resettable(boolean("Bold."))),
                ("italic", resettable(boolean("Italic."))),
                ("underline", resettable(boolean("Underline."))),
                ("size", resettable(json!({ "type": "number", "description": "Points, 1 to 409.5 in steps of 0.5." }))),
                ("color", resettable(color_schema())),
                ("font", resettable(font_schema())),
                ("fill", resettable(color_schema())),
                ("number_format", string("Excel's number format code, e.g. 0.00 or yyyy/m/d.")),
                ("horizontal_alignment", json!({ "enum": ["general", "left", "center", "right", "justify"] })),
                ("vertical_alignment", json!({ "enum": ["top", "center", "bottom", "justify"] })),
                ("wrap_text", resettable(boolean("Wrap the text in the cell."))),
                ("border", json!({ "enum": ["all", "outline", "bottom", "none"] })),
            ],
            &["document_id", "sheet", "range"],
        )
    },
    run: set_format,
};

fn structure_schema(rows: bool) -> Value {
    let at = if rows { json!({ "type": "integer", "minimum": 1, "description": "The row number (from 1)." }) } else { json!({ "description": "A column letter such as C, or a number from 1.", "type": ["string", "integer"] }) };
    object(&[document_id(), ("sheet", string("The sheet's name.")), ("at", at), ("count", json!({ "type": "integer", "minimum": 1, "description": "How many (default 1)." }))], &["document_id", "sheet", "at"])
}

/// A column named by a letter (`C`) or a number from 1; 0-based.
pub(crate) fn column_arg(name: &str, value: &Value) -> Result<u32, ToolError> {
    let bad = || ToolError::invalid(format!("{name} is a column letter such as C, or a number from 1 to 16384"));
    let n = match value {
        Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic()) && s.len() <= 3 => s.to_ascii_uppercase().bytes().fold(0u64, |n, b| n * 26 + u64::from(b - b'A') + 1),
        Value::Number(n) => n.as_u64().ok_or_else(bad)?,
        _ => return Err(bad()),
    };
    if !(1..=16384).contains(&n) {
        return Err(bad());
    }
    Ok(n as u32 - 1)
}

/// `at` and `count` of the row or column tools, 0-based: `(first, count)`.
pub(crate) fn span_args(args: &Value, rows: bool) -> Result<(u32, u32), ToolError> {
    let at = args.get("at").ok_or_else(|| ToolError::invalid("at is required"))?;
    let first = if rows {
        let n = at.as_u64().filter(|n| (1..=1_048_576).contains(n)).ok_or_else(|| ToolError::invalid("at is a row number from 1"))?;
        n as u32 - 1
    } else {
        column_arg("at", at)?
    };
    let count = args.opt_usize("count")?.unwrap_or(1);
    let limit = if rows { 1_048_576 } else { 16384 };
    if count == 0 || first as usize + count > limit {
        return Err(ToolError::new("out_of_range", format!("count {count} from {} goes past the sheet", first + 1)));
    }
    Ok((first, count as u32))
}

fn structure(service: &mut Service, args: &Value, rows: bool, insert: bool) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let (at, count) = span_args(args, rows)?;
    let open = service.tool_document(id)?;
    let (sheet, _) = sheet_id(open, args.str_arg("sheet")?)?;
    let axis = if rows { Axis::Rows } else { Axis::Columns };
    let command = if insert { SheetCommand::Insert { sheet, axis, at, count } } else { SheetCommand::Delete { sheet, axis, at, count } };
    sheet_edit(service, id, vec![command], json!({ if insert { "inserted" } else { "deleted" }: count }))
}

fn insert_rows(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    structure(service, args, true, true)
}

fn insert_columns(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    structure(service, args, false, true)
}

fn delete_rows(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    structure(service, args, true, false)
}

fn delete_columns(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    structure(service, args, false, false)
}

fn move_sheet(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let to = args.usize_arg("index")?;
    let open = service.tool_document(id)?;
    let (sheet, name) = sheet_id(open, args.str_arg("sheet")?)?;
    let count = sheets_of(open)?.len();
    if to >= count {
        return Err(ToolError::new("out_of_range", format!("index {to}; the workbook has {count} sheets")));
    }
    sheet_edit(service, id, vec![SheetCommand::MoveSheet { sheet, to }], json!({ "sheet": name, "index": to }))
}

fn set_size(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    only_known(args, &["document_id", "sheet", "axis", "at", "count", "size"])?;
    let id = args.str_arg("document_id")?;
    let rows = match args.str_arg("axis")? {
        "row" => true,
        "column" => false,
        _ => return Err(ToolError::invalid("axis is column or row")),
    };
    let (first, count) = span_args(args, rows)?;
    let points = args.get("size").and_then(Value::as_f64).filter(|p| (0.0..=1790.0).contains(p)).ok_or_else(|| ToolError::invalid("size is a number of points, 0 (hidden) to 1790"))?;
    if rows && points > 409.5 {
        return Err(ToolError::invalid("a row is 409.5 points high at most"));
    }
    let open = service.tool_document(id)?;
    let (sheet, _) = sheet_id(open, args.str_arg("sheet")?)?;
    let axis = if rows { Axis::Rows } else { Axis::Columns };
    sheet_edit(service, id, vec![SheetCommand::SetSize { sheet, axis, first, last: first + count - 1, size: (points * 12700.0).round() as i64 }], json!({}))
}

fn merge_cells(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let range = parse_range(args.str_arg("range")?)?;
    if range.first_row == range.last_row && range.first_column == range.last_column {
        return Err(ToolError::invalid("range is a single cell: merge needs at least two"));
    }
    let center = args.opt_bool("center")?.unwrap_or(false);
    let open = service.tool_document(id)?;
    let (sheet, _) = sheet_id(open, args.str_arg("sheet")?)?;
    sheet_edit(service, id, vec![SheetCommand::Merge { sheet, range, center }], json!({}))
}

fn unmerge_cells(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let range = parse_range(args.str_arg("range")?)?;
    let open = service.tool_document(id)?;
    let (sheet, _) = sheet_id(open, args.str_arg("sheet")?)?;
    sheet_edit(service, id, vec![SheetCommand::Unmerge { sheet, range }], json!({}))
}

fn sort_range(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    let id = args.str_arg("document_id")?;
    let range = parse_range(args.str_arg("range")?)?;
    let list = args.get("keys").and_then(Value::as_array).filter(|l| !l.is_empty() && l.len() <= 64).ok_or_else(|| ToolError::invalid("keys is a list of { column, order? }"))?;
    let mut keys = Vec::new();
    for item in list {
        let column = column_arg("keys[].column", item.get("column").unwrap_or(&Value::Null))?;
        if column < range.first_column || column > range.last_column {
            return Err(ToolError::new("out_of_range", format!("keys[].column {} is outside the range", column_name(column))));
        }
        let ascending = match item.get("order").and_then(Value::as_str) {
            None | Some("ascending") => true,
            Some("descending") => false,
            _ => return Err(ToolError::invalid("keys[].order is ascending or descending")),
        };
        keys.push((column, SortBy::Value(ascending)));
    }
    let header = args.opt_bool("has_header")?.unwrap_or(false);
    let match_case = args.opt_bool("match_case")?.unwrap_or(false);
    let open = service.tool_document(id)?;
    let (sheet, _) = sheet_id(open, args.str_arg("sheet")?)?;
    sheet_edit(service, id, vec![SheetCommand::SortByKeys { sheet, range, keys, header, match_case }], json!({}))
}

fn check_data_quality(service: &mut Service, args: &Value) -> Result<Value, ToolError> {
    use ibis_doc_model::cell_name;
    use ibis_doc_model::data_cleanse::{
        ClusterOptions, FormatKind, HygieneOptions, cluster_variants, scan_format, scan_hygiene,
    };

    let sheet_name = args.opt_str("sheet")?;
    let range_arg = args.opt_str("range")?;
    let format_kind = match args.opt_str("format_kind")? {
        None => None,
        Some("postal") => Some(FormatKind::PostalCode),
        Some("phone") => Some(FormatKind::Phone),
        Some("email") => Some(FormatKind::Email),
        Some("corporate-number") => Some(FormatKind::CorporateNumber),
        Some(other) => return Err(ToolError::invalid(format!("unknown format_kind '{other}'"))),
    };
    let limit = args.opt_usize("limit")?.unwrap_or(50).clamp(1, 200);
    let parsed_range = range_arg.map(parse_range).transpose()?;

    let open = workbook_document(service, args.str_arg("document_id")?)?;
    let sheets = sheets_of(open)?;
    let selected = match sheet_name {
        Some(name) => std::slice::from_ref(find_sheet(&sheets, name)?),
        None => sheets.as_slice(),
    };

    let mut hygiene_changes = Vec::new();
    let mut variant_groups = Vec::new();
    let mut format_issues = Vec::new();
    let mut skipped_protected = 0usize;

    let hygiene_opts = HygieneOptions::default();
    let cluster_opts = ClusterOptions::default();

    for (_, sname, sheet) in selected {
        let mut plain: Vec<(u32, u32, &str)> = Vec::new();
        for cell in &sheet.cells {
            if let Some(r) = parsed_range {
                if cell.row < r.first_row
                    || cell.row > r.last_row
                    || cell.column < r.first_column
                    || cell.column > r.last_column
                {
                    continue;
                }
            }
            let CellValue::Text(text) = &cell.value else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            if cell.formula.is_some() || cell.runs.is_some() || cell.phonetic.is_some() {
                skipped_protected += 1;
                continue;
            }
            plain.push((cell.column, cell.row, text.as_str()));
        }

        let hygiene = scan_hygiene(plain.iter().copied(), &hygiene_opts);
        for c in hygiene.changes {
            if hygiene_changes.len() < limit {
                hygiene_changes.push(json!({
                    "sheet": sname,
                    "cell": cell_name(c.col, c.row),
                    "original": c.original,
                    "cleaned": c.cleaned,
                    "rules": c.rules,
                }));
            }
        }

        let clusters = cluster_variants(plain.iter().copied(), &cluster_opts);
        for g in clusters.groups {
            if variant_groups.len() < limit {
                let variants: Vec<Value> = g
                    .variants
                    .into_iter()
                    .map(|v| {
                        let cells: Vec<String> = v
                            .sample_locations
                            .into_iter()
                            .map(|(col, row)| cell_name(col, row))
                            .collect();
                        json!({ "value": v.value, "count": v.count, "sample_cells": cells })
                    })
                    .collect();
                variant_groups.push(json!({
                    "sheet": sname,
                    "suggested_representative": g.suggested_representative,
                    "total_count": g.total_count,
                    "variants": variants,
                }));
            }
        }

        if let Some(kind) = format_kind {
            let fmt = scan_format(plain.iter().copied(), kind);
            for issue in fmt.issues {
                if format_issues.len() < limit {
                    format_issues.push(json!({
                        "sheet": sname,
                        "cell": cell_name(issue.col, issue.row),
                        "value": issue.value,
                        "suggested": issue.suggested,
                        "is_invalid": issue.is_invalid,
                    }));
                }
            }
        }
    }

    Ok(json!({
        "hygiene_changes": hygiene_changes,
        "variant_groups": variant_groups,
        "format_issues": format_issues,
        "skipped_protected": skipped_protected,
    }))
}
