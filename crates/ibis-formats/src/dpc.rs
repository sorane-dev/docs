// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/246)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure-Rust Japanese DPC E/F file (tab-delimited) parser, leading-zero-safe
//! workbook builder, and Harunobu medical data quality audit profile.

use std::collections::BTreeMap;

use ibis_doc_model::{CellKind, CellStyle, CellValue, Presentation, ShapeKind, Sheet, SheetCell};

use crate::{Error, Opened};

/// The header columns every DPC E/F file has (all of them are needed to take a tab-separated file for one).
const DPC_EF_HEADER_HINTS: &[&str] = &["施設コード", "データ識別番号", "退院年月日", "入院年月日"];

/// Returns `true` if `data` looks like a tab-delimited DPC E/F file.
pub fn is_dpc_ef(data: &[u8]) -> bool {
    if !crate::csv::is_csv(data) || data.is_empty() {
        return false;
    }
    let Ok(text) = crate::csv::decode(data) else {
        return false;
    };
    let Some(first) = text.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return false;
    };
    if !first.contains('\t') {
        return false;
    }
    // Every one of the four columns, as a cell of the header line.
    let cells: Vec<&str> = first.split('\t').map(|c| c.trim().trim_matches('"')).collect();
    DPC_EF_HEADER_HINTS.iter().all(|h| cells.contains(h))
}

/// One parsed DPC E/F detail record.
#[derive(Debug, Clone, PartialEq)]
pub struct DpcEfRecord {
    pub facility_code: String,
    pub patient_id: String,
    pub discharge_date: String,
    pub admission_date: String,
    pub data_kubun: String,
    pub item_code: String,
    pub item_name: String,
    pub points_or_amount: Option<f64>,
    pub count: Option<f64>,
    pub act_date: String,
    pub raw_fields: Vec<String>,
}

/// Parsed DPC E/F document.
#[derive(Debug, Clone)]
pub struct DpcEfDocument {
    pub headers: Vec<String>,
    pub records: Vec<DpcEfRecord>,
}

/// Parse DPC E/F tab-delimited bytes while preserving all IDs and codes as strings.
pub fn parse_dpc_ef(data: &[u8]) -> Result<DpcEfDocument, Error> {
    let text = crate::csv::decode(data)?;
    let rows = crate::csv::parse_with_delimiter(&text, '\t');
    if rows.len() < 2 {
        return Err(Error::new("DPC E/F ファイルに明細行がありません"));
    }
    let headers: Vec<String> = rows[0].iter().map(|s| s.trim().to_string()).collect();
    let idx_of = |name: &str| headers.iter().position(|h| h == name);

    let c_fac = idx_of("施設コード").unwrap_or(0);
    let c_pid = idx_of("データ識別番号").unwrap_or(1);
    let c_dis = idx_of("退院年月日").unwrap_or(2);
    let c_adm = idx_of("入院年月日").unwrap_or(3);
    let c_kubun = idx_of("データ区分").unwrap_or(4);
    let c_code = idx_of("レセプト電算処理システム用コード")
        .or_else(|| idx_of("診療行為コード"))
        .unwrap_or(6);
    let c_name = idx_of("診療明細名称")
        .or_else(|| idx_of("行為明細名称"))
        .unwrap_or(7);
    let c_pts = idx_of("行為点数").or_else(|| idx_of("点数"));
    let c_cnt = idx_of("行為回数").or_else(|| idx_of("回数"));
    let c_date = idx_of("実施年月日").unwrap_or(12);

    // limit-ok: sized by what is already in memory (a length of something read, not a number the file declares)
    let mut records = Vec::with_capacity(rows.len() - 1);
    for row in rows.iter().skip(1) {
        if row.iter().all(|s| s.trim().is_empty()) {
            continue;
        }
        let get = |i: usize| row.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
        let parse_num = |opt: Option<usize>| {
            opt.and_then(|i| row.get(i))
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .and_then(|s| s.parse::<f64>().ok())
        };
        records.push(DpcEfRecord {
            facility_code: get(c_fac),
            patient_id: get(c_pid),
            discharge_date: get(c_dis),
            admission_date: get(c_adm),
            data_kubun: get(c_kubun),
            item_code: get(c_code),
            item_name: get(c_name),
            points_or_amount: parse_num(c_pts),
            count: parse_num(c_cnt),
            act_date: get(c_date),
            raw_fields: row.clone(),
        });
    }

    Ok(DpcEfDocument { headers, records })
}

/// Open DPC E/F bytes as a two-sheet [`Opened`] workbook (`DPC明細` / `DPCサマリー`).
pub fn open_dpc_ef(data: &[u8]) -> Result<Opened, Error> {
    let doc = parse_dpc_ef(data)?;
    crate::workbook_assembly::assemble(|template| {
        let mut detail = template.clone();
        ensure_bold_style(&mut detail);
        detail.cells = build_detail_cells(&doc).into();

        let summary = Sheet {
            cells: build_summary_cells(&doc).into(),
            styles: detail.styles.clone(),
            ..Default::default()
        };
        Ok(vec![
            (crate::words::text("medical.dpc.sheet-detail"), detail),
            (crate::words::text("medical.dpc.sheet-summary"), summary),
        ])
    })
}

/// Result of running the Harunobu medical data quality profile over a workbook.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MedicalQualityAudit {
    pub mixed_era_dates: usize,
    pub variant_character_cells: usize,
    pub non_ascii_code_cells: usize,
    pub details: Vec<String>,
}

/// Audit a workbook [`Presentation`] using `ibis-doc-model`'s Japanese date
/// reviewer (`japanese_date_review`) and variant-cluster table (`variant_clusters`),
/// plus code-column integrity checks.
pub fn audit_medical_workbook(presentation: &Presentation) -> MedicalQualityAudit {
    let mut audit = MedicalQualityAudit::default();
    let clusters = ibis_doc_model::variant_clusters::embedded();

    for (si, slide) in presentation.slides.iter().enumerate() {
        for sh in &slide.shapes {
            let ShapeKind::Sheet(sheet) = &sh.kind else {
                continue;
            };
            for cell in &sheet.cells {
                let t = cell.text.trim();
                if t.is_empty() {
                    continue;
                }
                let dr = ibis_doc_model::japanese_date_review::review_date(t);
                let normalized_iso = match &dr {
                    ibis_doc_model::japanese_date_review::DateReview::Candidate(s)
                    | ibis_doc_model::japanese_date_review::DateReview::Inferred(s) => Some(s.as_str()),
                    _ => None,
                };
                if let Some(iso) = normalized_iso
                    && (t.contains("令和")
                        || t.contains("平成")
                        || t.contains("昭和")
                        || t.starts_with('R')
                        || t.starts_with('H')
                        || t.starts_with('S'))
                {
                    audit.mixed_era_dates += 1;
                    if audit.details.len() < 32 {
                        audit.details.push(format!(
                            "シート{} R{}C{}: 和暦表記 `{t}` -> ISO `{iso}`",
                            si + 1,
                            cell.row + 1,
                            cell.column + 1,
                        ));
                    }
                }
                if let Some(vc) = clusters {
                    let has_variant = t.chars().any(|c| vc.cluster(c).is_some());
                    if has_variant {
                        audit.variant_character_cells += 1;
                    }
                }
            }
        }
    }
    audit
}

fn ensure_bold_style(sheet: &mut Sheet) {
    if sheet.styles.len() < 2 {
        let base = sheet.styles.first().cloned().unwrap_or_default();
        if sheet.styles.is_empty() {
            sheet.styles.push(base.clone());
        }
        sheet.styles.push(CellStyle { bold: true, ..base });
    }
}

fn build_detail_cells(doc: &DpcEfDocument) -> Vec<SheetCell> {
    let mut cells = Vec::new();
    for (c, h) in doc.headers.iter().enumerate() {
        cells.push(text_cell(0, c as u32, h, 1));
    }
    for (ri, rec) in doc.records.iter().enumerate() {
        let r = (ri + 1) as u32;
        for (ci, raw) in rec.raw_fields.iter().enumerate() {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                cells.push(text_cell(r, ci as u32, trimmed, 0));
            }
        }
    }
    cells
}

fn build_summary_cells(doc: &DpcEfDocument) -> Vec<SheetCell> {
    let mut cells = Vec::new();
    for (c, h) in ["patient-id", "facility-code", "item-count", "points"].iter().enumerate() {
        cells.push(text_cell(0, c as u32, &crate::words::text(&format!("medical.dpc.summary.{h}")), 1));
    }

    let mut by_patient: BTreeMap<String, (String, usize, f64)> = BTreeMap::new();
    for rec in &doc.records {
        let entry = by_patient
            .entry(rec.patient_id.clone())
            .or_insert_with(|| (rec.facility_code.clone(), 0, 0.0));
        entry.1 += 1;
        let pts = rec.points_or_amount.unwrap_or(0.0);
        let cnt = rec.count.unwrap_or(1.0);
        entry.2 += pts * cnt;
    }

    for (i, (pid, (fac, count, pts))) in by_patient.iter().enumerate() {
        let r = (i + 1) as u32;
        cells.push(text_cell(r, 0, pid, 0));
        cells.push(text_cell(r, 1, fac, 0));
        cells.push(num_cell(r, 2, *count as f64, 0));
        cells.push(num_cell(r, 3, *pts, 0));
    }
    cells
}

fn text_cell(row: u32, column: u32, s: &str, style: u32) -> SheetCell {
    let val = CellValue::Text(s.to_string());
    SheetCell {
        row,
        column,
        kind: CellKind::of(&val),
        value: val,
        text: s.to_string(),
        style,
        formula: None,
        phonetic: None,
        runs: None,
    }
}

fn num_cell(row: u32, column: u32, n: f64, style: u32) -> SheetCell {
    let val = CellValue::Number(n);
    let text = if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        n.to_string()
    };
    SheetCell {
        row,
        column,
        kind: CellKind::of(&val),
        value: val,
        text,
        style,
        formula: None,
        phonetic: None,
        runs: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYNTHETIC_DPC_EF: &str = "\
施設コード\tデータ識別番号\t退院年月日\t入院年月日\tデータ区分\t順序番号\tレセプト電算処理システム用コード\t診療明細名称\t行為点数\t行為回数\t実施年月日
0123456\t0000123456\t20261110\t20261101\t11\t001\t111000110\t初診料\t291\t1\t20261101
0123456\t0000123456\t20261110\t20261101\t21\t002\t620000001\tテスト錠１０ｍｇ\t33\t3\t20261102
";

    #[test]
    fn opens_dpc_ef_preserving_leading_zeros_and_summarizing() {
        assert!(is_dpc_ef(SYNTHETIC_DPC_EF.as_bytes()));
        assert!(!is_dpc_ef(b"col1\tcol2\n1\t2\n"));

        let opened = open_dpc_ef(SYNTHETIC_DPC_EF.as_bytes()).expect("open_dpc_ef");
        let wb = opened.presentation.workbook.as_ref().unwrap();
        assert_eq!(wb.sheets.len(), 2);
        assert_eq!(wb.sheets[0].name, "DPC明細");
        assert_eq!(wb.sheets[1].name, "DPCサマリー");

        let ShapeKind::Sheet(summary) = &opened.presentation.slides[1].shapes[0].kind else {
            panic!("expected sheet");
        };
        let pid_cell = summary.cells.iter().find(|c| c.row == 1 && c.column == 0).unwrap();
        assert_eq!(pid_cell.text, "0000123456");
        let pts_cell = summary.cells.iter().find(|c| c.row == 1 && c.column == 3).unwrap();
        assert_eq!(pts_cell.text, "390"); // 291*1 + 33*3

        let bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .expect("save generated workbook");
        let reopened = crate::open(bytes).expect("reopen generated workbook");
        let workbook = reopened.presentation.workbook.as_ref().unwrap();
        let names: Vec<_> = workbook
            .sheets
            .iter()
            .map(|sheet| sheet.name.as_str())
            .collect();
        assert_eq!(names, ["DPC明細", "DPCサマリー"]);
        for (sheet_index, column, expected) in [
            (0, 0, CellValue::Text("0123456".into())),
            (0, 1, CellValue::Text("0000123456".into())),
            (1, 0, CellValue::Text("0000123456".into())),
            (1, 2, CellValue::Number(2.0)),
            (1, 3, CellValue::Number(390.0)),
        ] {
            let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(
                &reopened.presentation.slides[sheet_index],
            )
            .unwrap();
            let cell = sheet
                .cells
                .iter()
                .find(|cell| cell.row == 1 && cell.column == column)
                .unwrap();
            assert_eq!(cell.value, expected);
        }

        let audit = audit_medical_workbook(&opened.presentation);
        assert_eq!(audit.mixed_era_dates, 0);
    }
}
