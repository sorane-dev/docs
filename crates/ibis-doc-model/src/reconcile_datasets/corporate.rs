// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

use std::io::Read;
use std::sync::{Arc, OnceLock};

use super::ReconcileDatasets;

const MAX_ROWS: usize = 8_000_000;
const CHECKPOINT_INTERVAL: usize = 128;

pub(super) struct CorporateSource {
    numbers: Vec<u8>,
    names: Vec<u8>,
    name_ids: Vec<u8>,
    index: OnceLock<Option<Vec<u64>>>,
    dictionary: OnceLock<Option<TextDictionary>>,
    addresses: Option<(Vec<u8>, Vec<u8>)>,
    address_dictionary: OnceLock<Option<TextDictionary>>,
}

struct TextDictionary {
    names: Vec<u8>,
    name_ids: Vec<u8>,
    checkpoints: Vec<(usize, Vec<u8>)>,
    count: usize,
}

impl ReconcileDatasets {
    /// Register a set of matching v1 compressed number and name files.
    pub fn register_corporate_v1(
        &mut self,
        numbers: Vec<u8>,
        names: Vec<u8>,
        name_ids: Vec<u8>,
    ) -> Result<(), &'static str> {
        self.register_corporate_with_addresses_v1(numbers, names, name_ids, None)
    }

    /// Register the v1 bundle with its optional address dictionary and rank map.
    pub fn register_corporate_with_addresses_v1(
        &mut self,
        numbers: Vec<u8>,
        names: Vec<u8>,
        name_ids: Vec<u8>,
        addresses: Option<(Vec<u8>, Vec<u8>)>,
    ) -> Result<(), &'static str> {
        for (asset, limit) in [
            (&numbers, 2 << 20),
            (&names, 24 << 20),
            (&name_ids, 24 << 20),
        ]
        .into_iter()
        .chain(
            addresses
                .iter()
                .flat_map(|(text, ids)| [(text, 24 << 20), (ids, 24 << 20)]),
        ) {
            if asset.len() > limit || !asset.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
                return Err("invalid corporate dataset asset");
            }
        }
        self.corporate = Some(Arc::new(CorporateSource {
            numbers,
            names,
            name_ids,
            index: OnceLock::new(),
            dictionary: OnceLock::new(),
            addresses,
            address_dictionary: OnceLock::new(),
        }));
        Ok(())
    }

    pub fn corporate_number_is_listed(&self, number: &str) -> Option<bool> {
        let source = self.corporate.as_ref()?;
        Some(source.rank(number).is_some_and(|rank| rank.is_ok()))
    }

    pub fn registered_corporate_address(&self, number: &str) -> Option<String> {
        let source = self.corporate.as_ref()?;
        let (text, ids) = source.addresses.as_ref()?;
        let position = source.rank(number)?.ok()?;
        let dictionary = source
            .address_dictionary
            .get_or_init(|| TextDictionary::load(text, ids, source.index.get()?.as_ref()?.len()))
            .as_ref()?;
        dictionary.text_at(position)
    }

    pub fn registered_corporate_name(&self, number: &str) -> Option<String> {
        let source = self.corporate.as_ref()?;
        let position = source.rank(number)?.ok()?;
        let dictionary = source
            .dictionary
            .get_or_init(|| {
                TextDictionary::load(
                    &source.names,
                    &source.name_ids,
                    source.index.get()?.as_ref()?.len(),
                )
            })
            .as_ref()?;
        dictionary.text_at(position)
    }
}

impl CorporateSource {
    fn rank(&self, number: &str) -> Option<Result<usize, usize>> {
        let body = number.get(1..)?.parse::<u64>().ok()?;
        let numbers = self
            .index
            .get_or_init(|| {
                let bytes = decompress(&self.numbers, 12 << 20)?;
                let mut offset = 0;
                let mut previous = 0_u64;
                let mut numbers = Vec::with_capacity(bytes.len().min(MAX_ROWS));
                while offset < bytes.len() && numbers.len() < MAX_ROWS {
                    let next = previous.checked_add(varint(&bytes, &mut offset)?)?;
                    if next >= 1_000_000_000_000 || (!numbers.is_empty() && next <= previous) {
                        return None;
                    }
                    numbers.push(next);
                    previous = next;
                }
                (offset == bytes.len() && !numbers.is_empty()).then_some(numbers)
            })
            .as_ref()?;
        Some(numbers.binary_search(&body))
    }
}

impl TextDictionary {
    fn load(names: &[u8], name_ids: &[u8], rows: usize) -> Option<Self> {
        let names = decompress(names, 96 << 20)?;
        let name_ids = decompress(name_ids, rows * 3)?;
        if name_ids.len() != rows * 3 {
            return None;
        }
        let mut count = 0;
        let mut offset = 0;
        let mut previous = Vec::new();
        let mut checkpoints = Vec::new();
        while offset < names.len() && count < MAX_ROWS {
            if count % CHECKPOINT_INTERVAL == 0 {
                checkpoints.push((offset, previous.clone()));
            }
            read_name(&names, &mut offset, &mut previous)?;
            count += 1;
        }
        (offset == names.len()).then_some(Self {
            names,
            name_ids,
            checkpoints,
            count,
        })
    }

    fn text_at(&self, position: usize) -> Option<String> {
        let rows = self.name_ids.len() / 3;
        let id = u32::from_le_bytes([
            *self.name_ids.get(position)?,
            *self.name_ids.get(position + rows)?,
            *self.name_ids.get(position + 2 * rows)?,
            0,
        ]) as usize;
        if id >= self.count {
            return None;
        }
        let (mut offset, mut previous) = self.checkpoints.get(id / CHECKPOINT_INTERVAL)?.clone();
        for _ in 0..=id % CHECKPOINT_INTERVAL {
            read_name(&self.names, &mut offset, &mut previous)?;
        }
        let escaped = String::from_utf8(previous).ok()?;
        let mut chars = escaped.chars();
        let mut name = String::new();
        while let Some(c) = chars.next() {
            name.push(if c == '\\' {
                match chars.next()? {
                    't' => '\t',
                    'r' => '\r',
                    'n' => '\n',
                    '\\' => '\\',
                    _ => return None,
                }
            } else {
                c
            });
        }
        Some(name)
    }
}

fn read_name(bytes: &[u8], offset: &mut usize, previous: &mut Vec<u8>) -> Option<()> {
    let prefix = usize::try_from(varint(bytes, offset)?).ok()?;
    let len = usize::try_from(varint(bytes, offset)?).ok()?;
    let end = offset.checked_add(len)?;
    if prefix > previous.len() || prefix.checked_add(len)? > 4096 {
        return None;
    }
    previous.truncate(prefix);
    previous.extend_from_slice(bytes.get(*offset..end)?);
    *offset = end;
    Some(())
}

fn varint(bytes: &[u8], offset: &mut usize) -> Option<u64> {
    let mut value = 0;
    for shift in (0..56).step_by(7) {
        let byte = *bytes.get(*offset)?;
        *offset += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}

fn decompress(source: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut output = Vec::new();
    ruzstd::decoding::StreamingDecoder::new(source)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut output)
        .ok()?;
    (output.len() <= limit).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BookView, Presentation};
    use ibis_calc::{CellValue, recalc::evaluate, value::CellError};
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};

    #[test]
    fn corporate_dictionary_grades_public_listing_and_trade_name() {
        // Two valid numbers sharing the same public trade name; the second ID
        // tests lookup through the three byte lanes.
        let mut previous = 0;
        let mut numbers = Vec::new();
        for body in [10_001_028_939_u64, 10_001_028_940] {
            let mut delta = body - previous;
            while delta >= 128 {
                numbers.push((delta & 127) as u8 | 128);
                delta >>= 7;
            }
            numbers.push(delta as u8);
            previous = body;
        }
        let name = "株式会社北栄".as_bytes();
        let mut names = vec![0, name.len() as u8];
        names.extend_from_slice(name);
        let compress = |bytes: &[u8]| compress_to_vec(bytes, CompressionLevel::Uncompressed);
        let mut registry = ReconcileDatasets::default();
        let address = "北海道札幌市中央区旭ケ丘３丁目５番１０号".as_bytes();
        let mut addresses = vec![0, address.len() as u8];
        addresses.extend_from_slice(address);
        registry
            .register_corporate_with_addresses_v1(
                compress(&numbers),
                compress(&names),
                compress(&[0; 6]),
                Some((compress(&addresses), compress(&[0; 6]))),
            )
            .unwrap();
        let presentation = Presentation::new();
        let book = BookView::new(&presentation).with_reconcile_datasets(Arc::new(registry));
        let eval = |formula| evaluate(&book, (0, 0, 0), formula).0;
        assert_eq!(
            eval(r#"SORANE.FIELDMATCH(1010001028939,1010001028939,"corporate-number")"#),
            CellValue::Number(2.0)
        );
        assert_eq!(
            eval(r#"SORANE.FIELDMATCH(7010001065919,7010001065919,"corporate-number")"#),
            CellValue::Error(CellError::NA)
        );
        assert_eq!(
            eval(r#"SORANE.FIELDMATCH(1010001028939,"株式会社北栄","corporate-name")"#),
            CellValue::Number(2.0)
        );
        assert_eq!(
            eval(r#"SORANE.FIELDMATCH(1010001028939,"（株） 北栄","corporate-name")"#),
            CellValue::Number(1.0)
        );
        assert_eq!(
            eval(r#"SORANE.FIELDMATCH(1010001028939,"有限会社北栄","corporate-name")"#),
            CellValue::Number(0.0)
        );
        assert_eq!(
            eval(
                r#"SORANE.FIELDMATCH(1010001028939,"北海道札幌市中央区旭ケ丘3-5-10","corporate-address")"#
            ),
            CellValue::Number(2.0),
        );
        assert_eq!(
            eval(
                r#"SORANE.FIELDMATCH(1010001028939,"北海道札幌市中央区旭ケ丘3-5-11","corporate-address")"#
            ),
            CellValue::Number(0.0),
        );
        assert_eq!(
            eval(
                r#"SORANE.FIELDMATCH(7010001065919,"北海道札幌市中央区旭ケ丘3-5-10","corporate-address")"#
            ),
            CellValue::Error(CellError::NA),
        );
    }
}
