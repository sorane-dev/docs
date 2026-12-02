// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Additional lazy-loaded in-memory indexes for `ExternalReconcileRegistry`
//! (Issue #262): corporate numbers, name/reading dictionaries, external variant
//! clusters (MJ), and phone area-code / JIS municipality masters.

use std::collections::{HashMap, HashSet};

fn parse_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(ch);
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == ',' {
            fields.push(cur.trim().to_owned());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    fields.push(cur.trim().to_owned());
    fields
}

fn normalize_digits(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '0'..='9' => Some(c),
            '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32),
            _ => None,
        })
        .collect()
}

fn normalize_kana(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| {
            // Convert Hiragana (U+3041..=U+3096) to Katakana (U+30A1..=U+30F6)
            if ('\u{3041}'..='\u{3096}').contains(&c) {
                char::from_u32(c as u32 + 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorporateRecord {
    pub name: String,
    pub address: String,
}

#[derive(Debug, Default)]
pub struct InMemoryCorporateIndex {
    records: HashMap<String, CorporateRecord>,
}

impl InMemoryCorporateIndex {
    pub fn from_csv_lines_owned(lines: &mut dyn Iterator<Item = String>) -> Result<Self, String> {
        let mut records = HashMap::new();
        for (idx, line) in lines.enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let cols = parse_csv_row(trimmed);
            if cols.len() < 2 {
                continue;
            }
            let num = normalize_digits(&cols[0]);
            if idx == 0 && num.is_empty() {
                continue;
            }
            if num.len() != 13 {
                continue;
            }
            let name = cols.get(1).cloned().unwrap_or_default();
            let address = cols.get(2).cloned().unwrap_or_default();
            if !name.is_empty() {
                records.insert(num, CorporateRecord { name, address });
            }
        }
        if records.is_empty() {
            return Err("No valid 13-digit corporate records found in CSV".to_owned());
        }
        Ok(Self { records })
    }

    pub fn is_listed(&self, number: &str) -> Option<bool> {
        let norm = normalize_digits(number);
        if norm.len() != 13 {
            return None;
        }
        Some(self.records.contains_key(&norm))
    }

    pub fn name(&self, number: &str) -> Option<String> {
        let norm = normalize_digits(number);
        self.records.get(&norm).map(|r| r.name.clone())
    }

    pub fn address(&self, number: &str) -> Option<String> {
        let norm = normalize_digits(number);
        self.records
            .get(&norm)
            .filter(|r| !r.address.is_empty())
            .map(|r| r.address.clone())
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn estimated_memory_bytes(&self) -> usize {
        self.records.len() * 128
    }
}

#[derive(Debug, Default)]
pub struct InMemoryNameDictionary {
    readings: HashMap<String, HashSet<String>>,
}

impl InMemoryNameDictionary {
    pub fn from_csv_lines_owned(lines: &mut dyn Iterator<Item = String>) -> Result<Self, String> {
        let mut readings: HashMap<String, HashSet<String>> = HashMap::new();
        for (idx, line) in lines.enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let cols = parse_csv_row(trimmed);
            if cols.len() < 2 {
                continue;
            }
            if idx == 0 && (cols[0].eq_ignore_ascii_case("surface") || cols[0] == "表記") {
                continue;
            }
            let surface: String = cols[0].chars().filter(|c| !c.is_whitespace()).collect();
            let reading = normalize_kana(&cols[1]);
            if !surface.is_empty() && !reading.is_empty() {
                readings.entry(surface).or_default().insert(reading);
            }
        }
        if readings.is_empty() {
            return Err("No valid name/reading entries found in CSV".to_owned());
        }
        Ok(Self { readings })
    }

    pub fn lookup(&self, surface: &str) -> Option<Vec<String>> {
        let key: String = surface.chars().filter(|c| !c.is_whitespace()).collect();
        self.readings.get(&key).map(|set| {
            let mut v: Vec<String> = set.iter().cloned().collect();
            v.sort();
            v
        })
    }

    pub fn reading_matches(&self, surface: &str, reading: &str) -> Option<bool> {
        let key: String = surface.chars().filter(|c| !c.is_whitespace()).collect();
        let set = self.readings.get(&key)?;
        let norm_reading = normalize_kana(reading);
        Some(set.contains(&norm_reading))
    }

    pub fn len(&self) -> usize {
        self.readings.len()
    }

    pub fn estimated_memory_bytes(&self) -> usize {
        self.readings.len() * 96
    }
}

#[derive(Debug, Default)]
pub struct InMemoryVariantClusterIndex {
    clusters: HashMap<char, u32>,
}

impl InMemoryVariantClusterIndex {
    pub fn from_csv_lines_owned(lines: &mut dyn Iterator<Item = String>) -> Result<Self, String> {
        let mut clusters = HashMap::new();
        for (idx, line) in lines.enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let cols = parse_csv_row(trimmed);
            if cols.len() < 2 {
                continue;
            }
            if idx == 0 && (cols[0].eq_ignore_ascii_case("char") || cols[0] == "文字") {
                continue;
            }
            let mut chars = cols[0].chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                continue;
            };
            if let Ok(cid) = cols[1].parse::<u32>() {
                clusters.insert(ch, cid);
            }
        }
        if clusters.is_empty() {
            return Err("No valid character/cluster_id rows found in CSV".to_owned());
        }
        Ok(Self { clusters })
    }

    pub fn cluster_index(&self, ch: char) -> Option<u32> {
        self.clusters.get(&ch).copied()
    }

    pub fn len(&self) -> usize {
        self.clusters.len()
    }

    pub fn estimated_memory_bytes(&self) -> usize {
        self.clusters.len() * 24
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MunicipalityRecord {
    pub prefecture: String,
    pub municipality: String,
    pub area_code: String,
}

#[derive(Debug, Default)]
pub struct InMemoryPhoneMunicipalityIndex {
    by_code: HashMap<String, MunicipalityRecord>,
    // A stored None is an ambiguous prefix, distinct from an absent prefix.
    area_to_prefecture: HashMap<String, Option<String>>,
    area_prefixes: Vec<String>,
}

impl InMemoryPhoneMunicipalityIndex {
    pub fn from_csv_lines_owned(lines: &mut dyn Iterator<Item = String>) -> Result<Self, String> {
        let mut by_code = HashMap::new();
        let mut area_to_prefecture = HashMap::new();
        for (idx, line) in lines.enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let cols = parse_csv_row(trimmed);
            if cols.len() < 3 {
                continue;
            }
            if idx == 0 && (cols[0].eq_ignore_ascii_case("code") || cols[0] == "団体コード") {
                continue;
            }
            let code = normalize_digits(&cols[0]);
            if code.is_empty() {
                continue;
            }
            let prefecture = cols[1].clone();
            let municipality = cols[2].clone();
            let area_code = cols.get(3).map(|s| normalize_digits(s)).unwrap_or_default();
            if !area_code.is_empty() && !prefecture.is_empty() {
                area_to_prefecture
                    .entry(area_code.clone())
                    .and_modify(|state: &mut Option<String>| {
                        if state.as_deref().is_some_and(|existing| existing != prefecture.as_str()) {
                            *state = None;
                        }
                    })
                    .or_insert_with(|| Some(prefecture.clone()));
            }
            by_code.insert(
                code,
                MunicipalityRecord {
                    prefecture,
                    municipality,
                    area_code,
                },
            );
        }
        if by_code.is_empty() {
            return Err("No valid municipality/area-code rows found in CSV".to_owned());
        }
        let mut area_prefixes: Vec<String> = area_to_prefecture.keys().cloned().collect();
        area_prefixes.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        Ok(Self {
            by_code,
            area_to_prefecture,
            area_prefixes,
        })
    }

    pub fn municipality_by_code(&self, code: &str) -> Option<(String, String)> {
        let norm = normalize_digits(code);
        self.by_code
            .get(&norm)
            .map(|r| (r.prefecture.clone(), r.municipality.clone()))
    }

    pub fn area_code_prefecture(&self, phone: &str) -> Option<String> {
        let digits = normalize_digits(phone);
        for prefix in &self.area_prefixes {
            if digits.starts_with(prefix) {
                // The longest matching prefix wins, even if it is ambiguous.
                return self.area_to_prefecture.get(prefix).cloned().flatten();
            }
        }
        None
    }

    pub fn len(&self) -> usize {
        self.by_code.len()
    }

    pub fn estimated_memory_bytes(&self) -> usize {
        self.by_code.len() * 112 + self.area_to_prefecture.len() * 48
    }
}
