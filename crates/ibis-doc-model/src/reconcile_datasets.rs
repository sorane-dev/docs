// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Optional, caller-supplied datasets for workbook reconciliation.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use ibis_calc::functions::normalize_corporate_number_text;

/// Name and location as published in a National Tax Agency record.
#[derive(Debug, PartialEq, Eq)]
pub struct CorporateRecord {
    pub name: String,
    pub address: String,
    pub process: String,
    pub change_date: String,
    pub closure_date: String,
    pub successor_number: String,
    pub latest: bool,
}

enum CsvSource {
    Path(PathBuf),
    Bytes(Arc<[u8]>),
}

type CorporateIndex = HashMap<u64, Vec<CorporateRecord>>;

/// External data is indexed on first lookup. This registry belongs to the
/// caller and is never attached to a saved workbook.
#[derive(Default)]
pub struct ExternalReconcileRegistry {
    corporate_sources: Vec<CsvSource>,
    corporate_index: OnceLock<io::Result<CorporateIndex>>,
}

impl ExternalReconcileRegistry {
    /// Add an extracted UTF-8 NTA download without opening the file.
    pub fn register_corporate_csv_path(&mut self, path: impl Into<PathBuf>) {
        self.corporate_sources.push(CsvSource::Path(path.into()));
        self.corporate_index.take();
    }

    /// Add an extracted UTF-8 NTA download, such as a browser-selected file.
    pub fn register_corporate_csv_bytes(&mut self, bytes: impl Into<Arc<[u8]>>) {
        self.corporate_sources.push(CsvSource::Bytes(bytes.into()));
        self.corporate_index.take();
    }

    /// Return published rows for a number. An empty slice means no row was
    /// found in the supplied snapshots, whose geographic coverage may vary.
    pub fn corporate_records(&self, number: &str) -> io::Result<&[CorporateRecord]> {
        let Some(number) = corporate_key(number) else {
            return Ok(&[]);
        };
        match self
            .corporate_index
            .get_or_init(|| self.build_corporate_index())
        {
            Ok(index) => Ok(index.get(&number).map_or(&[], Vec::as_slice)),
            Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
        }
    }

    pub(crate) fn corporate_number_is_listed(&self, number: &str) -> Option<bool> {
        if self.corporate_sources.is_empty() {
            return None;
        }
        Some(
            self.corporate_records(number)
                .is_ok_and(|rows| !rows.is_empty()),
        )
    }

    fn build_corporate_index(&self) -> io::Result<CorporateIndex> {
        let mut index = HashMap::new();
        for source in &self.corporate_sources {
            match source {
                CsvSource::Path(path) => ingest_corporate_csv(File::open(path)?, &mut index)?,
                CsvSource::Bytes(bytes) => ingest_corporate_csv(bytes.as_ref(), &mut index)?,
            }
        }
        Ok(index)
    }
}

fn corporate_key(number: &str) -> Option<u64> {
    normalize_corporate_number_text(number)?.parse().ok()
}

fn ingest_corporate_csv(source: impl Read, index: &mut CorporateIndex) -> io::Result<()> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(source);
    let mut row = csv::StringRecord::new();
    while reader.read_record(&mut row)? {
        // Positions follow the NTA's headerless CSV resource definition.
        if row.len() != 30 || row[0].parse::<u64>().is_err() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a 30-column NTA corporate CSV row",
            ));
        }
        if &row[29] == "1" {
            continue;
        }
        let number = corporate_key(&row[1]).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid corporate number in NTA CSV",
            )
        })?;
        let address = if row[16].is_empty() {
            [&row[9], &row[10], &row[11]].concat()
        } else {
            row[16].to_owned()
        };
        index.entry(number).or_default().push(CorporateRecord {
            name: row[6].to_owned(),
            address,
            process: row[2].to_owned(),
            change_date: row[5].to_owned(),
            closure_date: row[18].to_owned(),
            successor_number: row[20].to_owned(),
            latest: &row[23] == "1",
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BookView, Presentation};
    use ibis_calc::CellValue;
    use ibis_calc::recalc::evaluate;
    use ibis_calc::value::CellError;

    const LISTED: &str = "1180301018771";
    const OTHER: &str = "7010001065919";
    const SELF_MATCH: &str =
        r#"SORANE.FIELDMATCH("１１８０－３０１０－１８７７１",1180301018771,"corporate-number")"#;

    fn csv() -> Vec<u8> {
        let mut row = [""; 30];
        row[0] = "1";
        row[1] = LISTED;
        row[2] = "21";
        row[5] = "2026-01-01";
        row[6] = "\"合成,法人\"";
        row[9] = "東京都";
        row[10] = "千代田区";
        row[11] = "１番地";
        row[18] = "2026-01-01";
        row[20] = OTHER;
        row[23] = "1";
        row[29] = "0";
        let published = row.join(",");
        row[0] = "2";
        row[1] = OTHER;
        row[29] = "1";
        format!("\u{feff}{published}\r\n{}\r\n", row.join(",")).into_bytes()
    }

    #[test]
    fn corporate_csv_loads_only_for_an_equal_valid_number() {
        let presentation = Presentation::new();
        let mut registry = ExternalReconcileRegistry::default();
        registry.register_corporate_csv_bytes(csv());
        let book = BookView::new(&presentation).with_reconcile_registry(&registry);
        let eval = |formula| evaluate(&book, (0, 0, 0), formula).0;

        assert_eq!(
            eval(r#"SORANE.FIELDMATCH(1180301018771,7010001065919,"corporate-number")"#),
            CellValue::Number(0.0)
        );
        assert!(registry.corporate_index.get().is_none());
        assert_eq!(eval(SELF_MATCH), CellValue::Number(2.0));
        assert_eq!(
            eval(r#"SORANE.FIELDMATCH(7010001065919,7010001065919,"corporate-number")"#),
            CellValue::Error(CellError::NA)
        );
        let rows = registry.corporate_records(LISTED).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "合成,法人");
        assert_eq!(rows[0].address, "東京都千代田区１番地");
        assert_eq!(rows[0].successor_number, OTHER);
    }

    #[test]
    fn missing_or_invalid_dataset_does_not_confirm_a_listing() {
        let presentation = Presentation::new();
        let mut registry = ExternalReconcileRegistry::default();
        let eval = |registry: &ExternalReconcileRegistry| {
            let book = BookView::new(&presentation).with_reconcile_registry(registry);
            evaluate(&book, (0, 0, 0), SELF_MATCH).0
        };
        assert_eq!(eval(&registry), CellValue::Number(2.0));
        registry.register_corporate_csv_bytes(b"bad csv".to_vec());
        assert_eq!(eval(&registry), CellValue::Error(CellError::NA));
        assert_eq!(
            registry.corporate_records(LISTED).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
