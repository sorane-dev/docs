// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Optional reference datasets shared by workbook calculation views.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, OnceLock, RwLock};

use flate2::read::GzDecoder;
use ibis_calc::eval::ReconciledAddress;
use ibis_calc::functions::address_chome_number;

const ABR_V1: [&str; 14] = [
    "lg_code",
    "machiaza_id",
    "machiaza_type",
    "pref",
    "county",
    "city",
    "ward",
    "oaza_cho",
    "chome",
    "koaza",
    "machiaza_dist",
    "status_flg",
    "efct_date",
    "ablt_date",
];
const MAX_CSV_BYTES: u64 = 80 * 1024 * 1024;

mod corporate;
mod invoice;

#[derive(Clone, Default)]
pub struct ReconcileDatasets {
    abr: Option<Arc<AbrSource>>,
    corporate: Option<Arc<corporate::CorporateSource>>,
    invoice: Option<Arc<invoice::InvoiceSource>>,
}

struct AbrSource {
    csv_gzip: Vec<u8>,
    snapshot: String,
    index: OnceLock<Option<AbrIndex>>,
}

static CURRENT: RwLock<Option<Arc<ReconcileDatasets>>> = RwLock::new(None);

/// Set the application's datasets. Existing calculation views retain their snapshot.
pub fn set_current(datasets: Option<Arc<ReconcileDatasets>>) {
    if let Ok(mut current) = CURRENT.write() {
        *current = datasets;
    }
}

/// Update a dataset without replacing unrelated sources.
pub fn update_current(
    update: impl FnOnce(&mut ReconcileDatasets) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let mut slot = CURRENT
        .write()
        .map_err(|_| "dataset registry unavailable")?;
    let mut datasets = slot.as_deref().cloned().unwrap_or_default();
    update(&mut datasets)?;
    *slot = Some(Arc::new(datasets));
    Ok(())
}

pub(crate) fn current() -> Option<Arc<ReconcileDatasets>> {
    CURRENT.read().ok()?.clone()
}

impl ReconcileDatasets {
    /// Install a versioned compressed town master. Build the index on first use.
    pub fn register_abr_town_v1(
        &mut self,
        csv_gzip: Vec<u8>,
        snapshot: String,
    ) -> Result<(), &'static str> {
        if !csv_gzip.starts_with(&[0x1f, 0x8b]) || csv_gzip.len() > 16 * 1024 * 1024 {
            return Err("invalid ABR gzip asset");
        }
        let date = snapshot.as_bytes();
        if date.len() != 10
            || date[4] != b'-'
            || date[7] != b'-'
            || !date
                .iter()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
        {
            return Err("invalid ABR snapshot date");
        }
        self.abr = Some(Arc::new(AbrSource {
            csv_gzip,
            snapshot,
            index: OnceLock::new(),
        }));
        Ok(())
    }

    pub fn resolve_address(&self, address: &str) -> Option<ReconciledAddress> {
        let source = self.abr.as_ref()?;
        source
            .index
            .get_or_init(|| {
                AbrIndex::load(GzDecoder::new(source.csv_gzip.as_slice()), &source.snapshot)
            })
            .as_ref()?
            .lookup(address)
    }
}

#[derive(Default)]
struct AbrIndex {
    prefixes: HashMap<Box<str>, Option<u64>>,
    max_chars: usize,
}

impl AbrIndex {
    fn load(input: impl Read, snapshot: &str) -> Option<Self> {
        let mut input = input.take(MAX_CSV_BYTES + 1);
        let mut reader = csv::Reader::from_reader(&mut input);
        if !reader.headers().ok()?.iter().eq(ABR_V1) {
            return None;
        }
        let mut row = csv::StringRecord::new();
        let mut index = Self::default();
        while reader.read_record(&mut row).ok()? {
            let town_key = digits(&row[0], 6)? * 10_000_000 + digits(&row[1], 7)?;
            if (!row[12].is_empty() && &row[12] > snapshot)
                || (!row[13].is_empty() && &row[13] <= snapshot)
            {
                continue;
            }
            if [&row[7], &row[8], &row[9]].into_iter().all(str::is_empty) {
                continue;
            }
            let suffix = [&row[8], &row[9]].concat();
            let alternate = address_chome_number(&basic_fold(&row[8]));
            let municipality = [&row[4], &row[5], &row[6]].concat();
            for pref in [&row[3], ""] {
                let town = &row[7];
                for town in [Some(town), town.strip_prefix("大字")]
                    .into_iter()
                    .flatten()
                {
                    let stem = format!("{pref}{municipality}{town}");
                    index.insert(&format!("{stem}{suffix}"), town_key);
                    if let Some(number) = &alternate {
                        index.insert(&format!("{stem}{number}丁目{}", &row[9]), town_key);
                        if row[9].is_empty() {
                            index.insert(&format!("{stem}{number}-"), town_key);
                        }
                    }
                }
            }
        }
        (input.limit() > 0).then_some(index)
    }

    fn insert(&mut self, prefix: &str, town: u64) {
        let key: String = basic_fold(prefix).chars().map(place_char).collect();
        self.max_chars = self.max_chars.max(key.chars().count());
        self.prefixes
            .entry(key.into_boxed_str())
            .and_modify(|previous| {
                if *previous != Some(town) {
                    *previous = None;
                }
            })
            .or_insert(Some(town));
    }

    fn lookup(&self, address: &str) -> Option<ReconciledAddress> {
        let address = normalize_chome(basic_fold(address));
        let mut key = String::new();
        let mut boundaries = Vec::new();
        for (offset, c) in address.char_indices().take(self.max_chars) {
            key.push(place_char(c));
            boundaries.push((key.len(), offset + c.len_utf8()));
        }
        for (key_end, address_end) in boundaries.into_iter().rev() {
            let prefix = &key[..key_end];
            let residual = &address[address_end..];
            if let Some(town) = self.prefixes.get(prefix) {
                if prefix.ends_with('-') && !residual.starts_with(|c: char| c.is_ascii_digit()) {
                    return None;
                }
                return town.map(|town_key| ReconciledAddress {
                    town_key,
                    residual: residual.strip_prefix('-').unwrap_or(residual).to_owned(),
                });
            }
        }
        None
    }
}

fn digits(text: &str, width: usize) -> Option<u64> {
    (text.len() == width && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn normalize_chome(mut address: String) -> String {
    if let Some(end) = address.find("丁目") {
        let start = address[..end]
            .char_indices()
            .rev()
            .find(|(_, c)| !c.is_ascii_digit() && !"〇零一二三四五六七八九十百千".contains(*c))
            .map_or(0, |(offset, c)| offset + c.len_utf8());
        if let Some(number) = address_chome_number(&address[start..end + "丁目".len()]) {
            address.replace_range(start..end, &number);
        }
    }
    address
}

fn basic_fold(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '０'..='９' => char::from_u32(u32::from(c) - 0xfee0).unwrap_or(c),
            '－' | '‐' | '‑' | '−' => '-',
            _ => c,
        })
        .collect()
}

fn place_char(c: char) -> char {
    match c {
        'ヶ' | 'ケ' | 'ヵ' | 'が' => 'が',
        _ => crate::variant_clusters::embedded()
            .and_then(|dictionary| dictionary.cluster(c))
            .map_or(c, |cluster| cluster.representative),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::{BookView, Presentation};
    use flate2::{Compression, write::GzEncoder};
    use ibis_calc::eval::Book;
    use ibis_calc::{CellValue, recalc::evaluate};

    #[test]
    fn fieldmatch_uses_unambiguous_abrs_and_keeps_the_building_suffix() {
        let mut raw = Vec::new();
        {
            let mut csv = csv::Writer::from_writer(&mut raw);
            csv.write_record(ABR_V1).unwrap();
            for row in [
                [
                    "011011",
                    "0001001",
                    "2",
                    "北海道",
                    "",
                    "札幌市",
                    "中央区",
                    "旭ケ丘",
                    "１丁目",
                    "",
                    "",
                    "1",
                    "",
                    "",
                ],
                [
                    "011011",
                    "0001002",
                    "2",
                    "北海道",
                    "",
                    "札幌市",
                    "中央区",
                    "旭ケ丘",
                    "２丁目",
                    "",
                    "",
                    "1",
                    "",
                    "",
                ],
                [
                    "012020",
                    "0002001",
                    "1",
                    "北海道",
                    "",
                    "仮市",
                    "",
                    "大字試町",
                    "",
                    "",
                    "",
                    "1",
                    "",
                    "",
                ],
                [
                    "022012",
                    "0002001",
                    "1",
                    "青森県",
                    "",
                    "仮市",
                    "",
                    "試町",
                    "",
                    "",
                    "",
                    "1",
                    "",
                    "",
                ],
                [
                    "032018",
                    "0003001",
                    "1",
                    "岩手県",
                    "",
                    "仮市",
                    "",
                    "試町",
                    "",
                    "",
                    "",
                    "1",
                    "",
                    "2026-01-01",
                ],
            ] {
                csv.write_record(row).unwrap();
            }
        }
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        gzip.write_all(&raw).unwrap();
        let mut datasets = ReconcileDatasets::default();
        datasets
            .register_abr_town_v1(gzip.finish().unwrap(), "2026-11-28".into())
            .unwrap();
        assert!(datasets.abr.as_ref().unwrap().index.get().is_none());
        let presentation = Presentation::new();
        let plain = BookView::new(&presentation);
        let book = BookView::new(&presentation).with_reconcile_datasets(Arc::new(datasets));
        let compare = |book: &BookView<'_>, a, b| {
            evaluate(
                book,
                (0, 0, 0),
                &format!(r#"SORANE.FIELDMATCH("{a}","{b}","address")"#),
            )
            .0
        };
        let left = "北海道札幌市中央区旭ヶ丘一丁目1-2";
        let right = "札幌市中央区旭ケ丘1-1-2";
        assert_eq!(compare(&plain, left, right), CellValue::Number(0.0));
        assert_eq!(compare(&book, left, right), CellValue::Number(1.0));
        assert_eq!(compare(&book, left, left), CellValue::Number(2.0));
        assert_eq!(
            compare(&book, left, "札幌市中央区旭ケ丘1-1-3"),
            CellValue::Number(0.0)
        );
        assert_eq!(
            compare(&book, left, "札幌市中央区旭ケ丘2-1-2"),
            CellValue::Number(0.0)
        );
        assert_eq!(
            compare(&book, "北海道仮市大字試町25", "仮市試町25"),
            CellValue::Number(0.0)
        );
        assert!(book.reconcile_address("岩手県仮市試町25").is_none());
    }
}
