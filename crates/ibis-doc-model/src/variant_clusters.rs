// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Read-only cluster lookup over a bitmap and contiguous membership arrays.
//! Cluster membership is not evidence of a direct relation or safe replacement.
use std::sync::{LazyLock, OnceLock};

const BLOB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/variant-clusters.zst"));
const DIRECTORY: usize = 4352;
static DICTIONARY: OnceLock<Option<VariantClusters>> = OnceLock::new();

/// Whether a dictionary was supplied at build time.
pub fn is_embedded() -> bool {
    !BLOB.is_empty()
}

pub fn embedded() -> Option<&'static VariantClusters> {
    DICTIONARY
        .get_or_init(|| VariantClusters::from_zstd(BLOB))
        .as_ref()
}

#[derive(Debug)]
pub struct VariantClusters {
    raw: Vec<u8>,
    count: usize,
    groups: usize,
    pages: usize,
    common: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cluster {
    pub representative: char,
    pub members: Vec<char>,
}
fn u16_at(d: &[u8], i: usize) -> usize {
    u16::from_le_bytes([d[i], d[i + 1]]) as usize
}
fn u32_at(d: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]])
}
impl VariantClusters {
    pub fn from_zstd(compressed: &[u8]) -> Option<Self> {
        Self::from_bytes(zstd_decode(compressed)?)
    }

    pub fn from_bytes(raw: Vec<u8>) -> Option<Self> {
        if raw.len() < 16 + DIRECTORY * 2 {
            return None;
        }
        let count = u32_at(&raw, 0) as usize;
        let groups = u32_at(&raw, 4) as usize;
        let pages = u32_at(&raw, 8) as usize;
        if count == 0
            || count > 0x110000
            || groups == 0
            || groups > u16::MAX as usize
            || pages == 0
            || pages > DIRECTORY
            || u32_at(&raw, 12) != 0
        {
            return None;
        }
        let common = (16 + DIRECTORY * 2)
            .checked_add(pages.checked_mul(36)?)?
            .checked_add(count.checked_mul(2)?)?;
        let len = common
            .checked_add((groups + 1).checked_mul(4)?)?
            .checked_add(groups.checked_mul(4)?)?
            .checked_add(count.checked_mul(4)?)?;
        if raw.len() != len {
            return None;
        }
        let mut next = 1;
        let mut rank = 0;
        for p in 0..DIRECTORY {
            let i = u16_at(&raw, 16 + p * 2);
            if i == 0 {
                continue;
            }
            if i != next || i > pages {
                return None;
            }
            let b = 16 + DIRECTORY * 2 + (i - 1) * 36;
            if u32_at(&raw, b) as usize != rank {
                return None;
            }
            for word in 0..8 {
                rank += u32_at(&raw, b + 4 + word * 4).count_ones() as usize;
            }
            next += 1;
        }
        if next != pages + 1 || rank != count {
            return None;
        }
        let values = 16 + DIRECTORY * 2 + pages * 36;
        for i in 0..count {
            if u16_at(&raw, values + i * 2) >= groups {
                return None;
            }
        }
        let mut prev = 0;
        for i in 0..=groups {
            let off = u32_at(&raw, common + i * 4) as usize;
            if off < prev || off > count {
                return None;
            }
            prev = off;
        }
        if u32_at(&raw, common) != 0 || prev != count {
            return None;
        }
        let reps = common + (groups + 1) * 4;
        let members = reps + groups * 4;
        for i in 0..groups {
            if char::from_u32(u32_at(&raw, reps + i * 4)).is_none() {
                return None;
            }
        }
        for i in 0..count {
            if char::from_u32(u32_at(&raw, members + i * 4)).is_none() {
                return None;
            }
        }
        Some(Self {
            raw,
            count,
            groups,
            pages,
            common,
        })
    }
    fn group(&self, c: char) -> Option<usize> {
        let cp = c as usize;
        let page = u16_at(&self.raw, 16 + (cp / 256) * 2);
        if page == 0 {
            return None;
        }
        let b = 16 + DIRECTORY * 2 + (page - 1) * 36;
        let bit = cp % 256;
        let word = bit / 32;
        let w = u32_at(&self.raw, b + 4 + word * 4);
        let mask = 1u32 << (bit % 32);
        if w & mask == 0 {
            return None;
        }
        let mut rank = u32_at(&self.raw, b) as usize;
        for i in 0..word {
            rank += u32_at(&self.raw, b + 4 + i * 4).count_ones() as usize;
        }
        rank += (w & (mask - 1)).count_ones() as usize;
        let values = 16 + DIRECTORY * 2 + self.pages * 36;
        Some(u16_at(&self.raw, values + rank * 2))
    }
    /// Stable within this dictionary snapshot, suitable for comparing cluster membership.
    pub fn cluster_index(&self, c: char) -> Option<u32> {
        self.group(c).map(|group| group as u32)
    }

    pub fn cluster_of(&self, c: char) -> Option<u32> {
        self.cluster_index(c)
    }

    pub fn cluster(&self, c: char) -> Option<Cluster> {
        let (representative, members) = self.members(self.cluster_of(c)?)?;
        Some(Cluster { representative, members })
    }

    pub fn members(&self, group: u32) -> Option<(char, Vec<char>)> {
        let group = usize::try_from(group).ok()?;
        if group >= self.groups {
            return None;
        }
        let c = self.common;
        let start = u32_at(&self.raw, c + group * 4) as usize;
        let end = u32_at(&self.raw, c + (group + 1) * 4) as usize;
        let reps = c + (self.groups + 1) * 4;
        let members = reps + self.groups * 4;
        let representative = char::from_u32(u32_at(&self.raw, reps + group * 4))?;
        let members = (start..end)
            .filter_map(|i| char::from_u32(u32_at(&self.raw, members + i * 4)))
            .collect();
        Some((representative, members))
    }
    pub fn len(&self) -> usize {
        self.count
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

const CLUSTERS: &[u8] = include_bytes!("../data/variant-clusters/basic/variant-clusters.zst");
const CONFUSABLES: &[u8] = include_bytes!("../data/variant-clusters/basic/confusables.zst");

/// How two characters are mixed up (the `kind` of `confusables.csv`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfusableKind {
    /// 通用字
    Interchangeable,
    /// 分化字
    Differentiated,
    /// 字形類似
    Similar,
    /// 特定用法の異体字
    Specialized,
    /// 紛らわしい字形
    Spoofing,
}

/// The pairs of characters that are not variants but are easily taken for one another.
pub struct Confusables(Vec<(char, char, ConfusableKind)>);

impl Confusables {
    /// The pairs of the decompressed bytes of `confusables.zst`.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let u32_at = |at: usize| bytes.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
        let count = u32_at(0)? as usize;
        if bytes.len() != 8usize.checked_add(count.checked_mul(12)?)? {
            return None;
        }
        let mut pairs = Vec::with_capacity(count);
        for i in 0..count {
            let at = 8 + i * 12;
            let kind = match u32_at(at + 8)? {
                1 => ConfusableKind::Interchangeable,
                2 => ConfusableKind::Differentiated,
                3 => ConfusableKind::Similar,
                4 => ConfusableKind::Specialized,
                5 => ConfusableKind::Spoofing,
                _ => return None,
            };
            pairs.push((char::from_u32(u32_at(at)?)?, char::from_u32(u32_at(at + 4)?)?, kind));
        }
        Some(Self(pairs))
    }

    /// How `a` and `b` are mixed up, if they are a pair (in either order).
    pub fn kind_of(&self, a: char, b: char) -> Option<ConfusableKind> {
        self.0.iter().find(|(x, y, _)| (*x == a && *y == b) || (*x == b && *y == a)).map(|(_, _, kind)| *kind)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The bytes of a zstd file: the `zstd` crate on the desktop, `ruzstd` elsewhere (the browser, which `zstd`'s backend does not build for, and iOS and
/// Android, where the `zstd` crate is not a dependency).
///
/// The output is capped at `MAX_DECODED` (RUSTSEC-2026-0344: a tiny zstd input can expand without limit): a dictionary that decodes to more is not read. (The bundled files are small and
/// trusted; the cap holds for any file given to `from_zstd` too.)
const MAX_DECODED: u64 = 16 * 1024 * 1024;

fn read_capped(reader: impl std::io::Read) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    reader.take(MAX_DECODED + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= MAX_DECODED).then_some(out)
}

#[cfg(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn zstd_decode(compressed: &[u8]) -> Option<Vec<u8>> {
    read_capped(zstd::stream::read::Decoder::new(compressed).ok()?)
}

#[cfg(not(all(feature = "data-sources", any(target_os = "macos", target_os = "windows", target_os = "linux"))))]
fn zstd_decode(compressed: &[u8]) -> Option<Vec<u8>> {
    read_capped(ruzstd::decoding::StreamingDecoder::new(compressed).ok()?)
}

static BASIC: LazyLock<Option<VariantClusters>> = LazyLock::new(|| VariantClusters::from_zstd(CLUSTERS));
static BASIC_CONFUSABLES: LazyLock<Option<Confusables>> =
    LazyLock::new(|| zstd_decode(CONFUSABLES).and_then(|bytes| Confusables::from_bytes(&bytes)));

/// The number of the cluster of the bundled basic dictionary that `c` is in (what `Book::name_variant_cluster` gives).
pub fn basic_cluster_of(c: char) -> Option<u32> {
    BASIC.as_ref()?.cluster_of(c)
}

/// The bundled basic dictionary of variants.
pub fn basic() -> Option<&'static VariantClusters> {
    BASIC.as_ref()
}

/// The bundled basic dictionary of characters that are easily mixed up.
pub fn basic_confusables() -> Option<&'static Confusables> {
    BASIC_CONFUSABLES.as_ref()
}

#[cfg(test)]
mod basic_tests {
    use super::{basic, basic_cluster_of, basic_confusables};

    /// RUSTSEC-2026-0344: a few hundred bytes of zstd that expand to 24 MiB are not decoded (the cap is 16 MiB), by the decoder of the desktop and by `ruzstd`'s (the browser, iOS, Android); one
    /// that expands to 1 MiB is.
    #[test]
    fn a_zstd_that_expands_past_the_cap_is_refused() {
        let bomb = zstd::stream::encode_all(&vec![0u8; 24 * 1024 * 1024][..], 3).expect("encodes");
        assert!(bomb.len() < 4096, "a tiny input ({} bytes)", bomb.len());
        assert!(super::zstd_decode(&bomb).is_none(), "the desktop's decoder stops at the cap");
        assert!(super::read_capped(ruzstd::decoding::StreamingDecoder::new(&bomb[..]).expect("a stream")).is_none(), "ruzstd's decoder stops at the cap");
        let fine = zstd::stream::encode_all(&vec![7u8; 1024 * 1024][..], 3).expect("encodes");
        assert_eq!(super::zstd_decode(&fine).map(|v| v.len()), Some(1024 * 1024));
        assert_eq!(super::read_capped(ruzstd::decoding::StreamingDecoder::new(&fine[..]).expect("a stream")).map(|v| v.len()), Some(1024 * 1024));
    }

    /// The basic edition of dict20261129d has 21,819 characters in 8,476 clusters and 775 pairs that are easily mixed up (its manifest), and every member is found in its own cluster.
    #[test]
    fn the_bundled_basic_dictionary_is_read_whole() {
        let dictionary = basic().expect("the dictionary reads");
        assert_eq!(dictionary.len(), 21819);
        assert_eq!(dictionary.groups, 8476);
        let mut found = 0;
        for group in 0..8476u32 {
            let (rep, members) = dictionary.members(group).expect("a cluster");
            assert!(members.contains(&rep), "the representative {rep} is a member of cluster {group}");
            for m in members {
                assert_eq!(basic_cluster_of(m), Some(group), "{m} is in cluster {group}");
                found += 1;
            }
        }
        assert_eq!(found, 21819);
        assert_eq!(basic_confusables().expect("the pairs read").len(), 775);
    }

    /// 髙 is a variant of 高, 﨑 of 崎; 托 and 拓 are different characters; a letter is in no cluster.
    #[test]
    fn variants_share_a_cluster() {
        assert!(basic_cluster_of('髙').is_some());
        assert_eq!(basic_cluster_of('髙'), basic_cluster_of('高'));
        assert_eq!(basic_cluster_of('﨑'), basic_cluster_of('崎'));
        assert_ne!(basic_cluster_of('托'), basic_cluster_of('拓'));
        assert_eq!(basic_cluster_of('a'), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Vec<u8> {
        let mut v = vec![0; 16 + DIRECTORY * 2];
        v[0..4].copy_from_slice(&2u32.to_le_bytes());
        v[4..8].copy_from_slice(&1u32.to_le_bytes());
        v[8..12].copy_from_slice(&1u32.to_le_bytes());
        v[16..18].copy_from_slice(&1u16.to_le_bytes());
        let mut page = [0u8; 36];
        page[12..16].copy_from_slice(&6u32.to_le_bytes());
        v.extend(page);
        v.extend([0u8; 4]);
        for x in [0u32, 2, 0x41, 0x41, 0x42] {
            v.extend(x.to_le_bytes());
        }
        v
    }
    #[test]
    fn missing_dictionary_is_reported() {
        if BLOB.is_empty() {
            assert!(!is_embedded());
            assert!(embedded().is_none());
        }
    }
    #[test]
    fn bundled_gjs_dictionary_is_used_by_field_match() {
        if option_env!("IBIS_VARIANT_BITMAP").is_some() {
            return;
        }
        let dict = embedded().expect("default gjs dictionary");
        assert_eq!(dict.len(), 34_509);
        let high = dict.cluster_index('高').expect("高 in bundled gjs dictionary");
        assert_eq!(dict.cluster_index('髙'), Some(high));
        let book = crate::Presentation::empty(crate::geometry::EmuSize::WIDESCREEN);
        let view = crate::sheet_calc::BookView::new(&book);
        for (formula, rank) in [
            (r#"SORANE.FIELDMATCH("塚本花子","塚本花子","name")"#, 1.0),
            (r#"SORANE.FIELDMATCH("塚本花子","塚本花子","name")"#, 2.0),
            (r#"SORANE.FIELDMATCH("髙橋花子","高橋花子","name")"#, 1.0),
        ] {
            assert_eq!(
                ibis_calc::recalc::evaluate(&view, (0, 0, 0), formula),
                (ibis_calc::CellValue::Number(rank), false),
            );
        }
    }

    #[test]
    fn lookup_and_reject_invalid_data() {
        let bytes = fixture();
        let d = VariantClusters::from_bytes(bytes.clone()).unwrap();
        assert_eq!(
            d.cluster('A'),
            Some(Cluster {
                representative: 'A',
                members: vec!['A', 'B']
            })
        );
        assert_eq!(d.cluster('B'), d.cluster('A'));
        assert_eq!(d.cluster('C'), None);
        assert!(VariantClusters::from_bytes(bytes[..bytes.len() - 1].to_vec()).is_none());
        let mut corrupt = bytes;
        corrupt[8] = 0;
        assert!(VariantClusters::from_bytes(corrupt).is_none());
    }
    #[test]
    #[ignore = "requires the locally reviewed cluster CSV and embedded bitmap"]
    fn local_snapshot_matches_every_member_and_absent_scalar() {
        let csv = std::fs::read_to_string(std::env::var("IBIS_VARIANT_CSV").unwrap()).unwrap();
        let dict = embedded().expect("build with IBIS_VARIANT_BITMAP");
        let mut expected = std::collections::BTreeMap::<char, (String, char)>::new();
        let mut groups = std::collections::BTreeMap::<String, Vec<char>>::new();
        for line in csv.lines().skip(1) {
            let r: Vec<_> = line.split(',').collect();
            let cp = char::from_u32(u32::from_str_radix(&r[0][2..], 16).unwrap()).unwrap();
            let rep = char::from_u32(u32::from_str_radix(&r[2][2..], 16).unwrap()).unwrap();
            expected.insert(cp, (r[1].to_owned(), rep));
            groups.entry(r[1].to_owned()).or_default().push(cp);
        }
        assert_eq!(dict.len(), expected.len());
        for (&cp, (id, rep)) in &expected {
            let cluster = dict.cluster(cp).unwrap();
            assert_eq!(cluster.representative, *rep);
            assert_eq!(cluster.members, groups[id]);
        }
        for code in 0..=0x10ffff {
            if let Some(c) = char::from_u32(code) {
                assert_eq!(
                    dict.group(c).is_some(),
                    expected.contains_key(&c),
                    "U+{code:04X}"
                );
            }
        }
    }
}
