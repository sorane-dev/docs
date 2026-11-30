// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::io::Read;
use std::sync::{Arc, OnceLock};

use flate2::read::MultiGzDecoder;
use ibis_calc::eval::convert::days_in_month;

use super::ReconcileDatasets;

pub(super) struct InvoiceSource {
    gzip: Vec<u8>,
    index: OnceLock<Option<InvoiceIndex>>,
}

struct InvoiceIndex {
    snapshot: u32,
    spans: Vec<Registration>,
}

#[derive(Clone, Copy)]
struct Registration {
    number: u64,
    start: u32,
    end: u32,
}

const MAGIC: &[u8; 8] = b"IBISINV1";
const MAX_ROWS: usize = 16_000_000;

impl ReconcileDatasets {
    /// Register a local snapshot. Decode and validate it on first use.
    pub fn register_invoice_v1(&mut self, gzip: Vec<u8>) -> Result<(), &'static str> {
        if !gzip.starts_with(&[0x1f, 0x8b]) || gzip.len() > 64 * 1024 * 1024 {
            return Err("invalid invoice registration asset");
        }
        self.invoice = Some(Arc::new(InvoiceSource {
            gzip,
            index: OnceLock::new(),
        }));
        Ok(())
    }

    pub fn invoice_registration_on(&self, number: u64, day: u32) -> Option<bool> {
        let source = self.invoice.as_ref()?;
        let index = source
            .index
            .get_or_init(|| InvoiceIndex::load(&source.gzip))
            .as_ref()?;
        if !(20231001..=index.snapshot).contains(&day) {
            return None;
        }
        let from = index.spans.partition_point(|record| record.number < number);
        let to = index
            .spans
            .partition_point(|record| record.number <= number);
        (from < to).then(|| {
            index.spans[from..to]
                .iter()
                .any(|record| record.start <= day && (record.end == 0 || day < record.end))
        })
    }
}

impl InvoiceIndex {
    fn load(gzip: &[u8]) -> Option<Self> {
        let mut decoder = MultiGzDecoder::new(gzip);
        let mut header = [0; 16];
        decoder.read_exact(&mut header).ok()?;
        if &header[..8] != MAGIC {
            return None;
        }
        let snapshot = u32::from_le_bytes(header[8..12].try_into().ok()?);
        let count = u32::from_le_bytes(header[12..].try_into().ok()?) as usize;
        if !valid_day(snapshot) || count == 0 || count > MAX_ROWS {
            return None;
        }
        let mut spans: Vec<Registration> = Vec::new();
        for _ in 0..count {
            let mut row = [0; 16];
            decoder.read_exact(&mut row).ok()?;
            let number = u64::from_le_bytes(row[..8].try_into().ok()?);
            let start = u32::from_le_bytes(row[8..12].try_into().ok()?);
            let end = u32::from_le_bytes(row[12..].try_into().ok()?);
            if number >= 10_000_000_000_000
                || !valid_day(start)
                || (end != 0 && (!valid_day(end) || end < start))
                || spans.last().is_some_and(|previous| {
                    (previous.number, previous.start) >= (number, start)
                        || (previous.number == number
                            && (previous.end == 0 || previous.end > start))
                })
            {
                return None;
            }
            spans.push(Registration { number, start, end });
        }
        if decoder.read(&mut [0]).ok()? != 0 {
            return None;
        }
        Some(Self { snapshot, spans })
    }
}

fn valid_day(date: u32) -> bool {
    let (year, month, day) = (date / 10_000, date / 100 % 100, date % 100);
    (1..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=days_in_month(i64::from(year), month)).contains(&day)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::{BookView, Presentation};
    use flate2::{Compression, write::GzEncoder};
    use ibis_calc::{CellValue, recalc::evaluate, value::CellError};

    #[test]
    fn invoice_matches_effective_dates_without_a_corporate_checksum() {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        gzip.write_all(MAGIC).unwrap();
        gzip.write_all(&20231130_u32.to_le_bytes()).unwrap();
        gzip.write_all(&2_u32.to_le_bytes()).unwrap();
        for (start, end) in [(20231005_u32, 20231023_u32), (20231030, 0)] {
            gzip.write_all(&5_u64.to_le_bytes()).unwrap();
            gzip.write_all(&start.to_le_bytes()).unwrap();
            gzip.write_all(&end.to_le_bytes()).unwrap();
        }
        let mut datasets = ReconcileDatasets::default();
        datasets
            .register_invoice_v1(gzip.finish().unwrap())
            .unwrap();
        let presentation = Presentation::new();
        let book = BookView::new(&presentation).with_reconcile_datasets(Arc::new(datasets));
        let formula = |number: &str, date: &str| {
            evaluate(
                &book,
                (0, 0, 0),
                &format!(r#"SORANE.FIELDMATCH("{number}",{date},"invoice-registration")"#),
            )
            .0
        };
        let number = "Ｔ００００００００００００５";
        assert_eq!(formula(number, r#""2023-10-05""#), CellValue::Number(2.0));
        assert_eq!(formula(number, r#""2023-10-23""#), CellValue::Number(0.0));
        assert_eq!(formula(number, "DATE(2023,10,30)"), CellValue::Number(2.0));
        assert_eq!(
            formula(number, r#""2023-12-01""#),
            CellValue::Error(CellError::NA)
        );
        assert_eq!(
            formula(number, r#""2023-10""#),
            CellValue::Error(CellError::NA)
        );
        assert_eq!(
            formula("T0000000000006", r#""2023-10-30""#),
            CellValue::Error(CellError::NA)
        );
    }
}
