// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Composite font families that pair a primary face (e.g. MJ / IPAmj) with
//! ordered companion faces (e.g. GJ, EX) from the same OpenType Font Collection
//! (`.otc`) or a known administrative font pair.
//!
//! See `docs/design/bunsen-otc-composite-family.md`.

use crate::shape_view::{CjkFace, late_opentype_index, system_opentype_index};

/// Static definition of a composite font family.
#[derive(Clone, Copy, Debug)]
pub struct CompositeFamilySpec {
    /// Primary (MJ / base) family names in English and Japanese.
    pub primary: &'static [&'static str],
    /// Ordered companion face groups (each group lists aliases of one companion face, e.g. GJ then EX).
    pub companions: &'static [&'static [&'static str]],
    /// Japanese typographic category served by this composite family.
    pub cjk_face: CjkFace,
}

const BUNSEN_MINCHO_PRIMARY: &[&str] = &["Bunsen Mincho", "文選明朝"]; // i18n-ok（フォントのファミリー名）
const BUNSEN_MINCHO_GJ: &[&str] = &["Bunsen Mincho GJ Face", "文選明朝 GJ面"]; // i18n-ok（フォントのファミリー名）

const BUNSEN_MINCHO_SCREEN_PRIMARY: &[&str] = &["Bunsen Mincho Screen", "文選明朝 画面版"]; // i18n-ok（フォントのファミリー名）
const BUNSEN_MINCHO_SCREEN_GJ: &[&str] = &["Bunsen Mincho Screen GJ Face", "文選明朝 画面版 GJ面"]; // i18n-ok（フォントのファミリー名）

const BUNSEN_KAGE_MINCHO_PRIMARY: &[&str] = &["Bunsen KAGE Mincho", "文選KAGE明朝"]; // i18n-ok（フォントのファミリー名）
const BUNSEN_KAGE_MINCHO_GJ: &[&str] = &["Bunsen KAGE Mincho GJ Face", "文選KAGE明朝 GJ面"]; // i18n-ok（フォントのファミリー名）
const BUNSEN_KAGE_MINCHO_EX: &[&str] = &["Bunsen KAGE Mincho EX Face", "文選KAGE明朝 EX面"]; // i18n-ok（フォントのファミリー名）

const BUNSEN_GOTHIC_PRIMARY: &[&str] = &["Bunsen Gothic", "文選ゴシック"]; // i18n-ok（フォントのファミリー名）
const BUNSEN_GOTHIC_GJ: &[&str] = &["Bunsen Gothic GJ Face", "文選ゴシック GJ面"]; // i18n-ok（フォントのファミリー名）

const BUNSEN_KAGE_GOTHIC_PRIMARY: &[&str] = &["Bunsen KAGE Gothic", "文選KAGEゴシック"]; // i18n-ok（フォントのファミリー名）
const BUNSEN_KAGE_GOTHIC_GJ: &[&str] = &["Bunsen KAGE Gothic GJ Face", "文選KAGEゴシック GJ面"]; // i18n-ok（フォントのファミリー名）
const BUNSEN_KAGE_GOTHIC_EX: &[&str] = &["Bunsen KAGE Gothic EX Face", "文選KAGEゴシック EX面"]; // i18n-ok（フォントのファミリー名）

const IPAMJ_PRIMARY: &[&str] = &["IPAmjMincho", "IPAmj明朝", "IPAmj Mincho"]; // i18n-ok（フォントのファミリー名）
const ACGJ_COMPANION: &[&str] = &["Add Character_GJMincho", "追加文字行政事務標準明朝"]; // i18n-ok（フォントのファミリー名）

/// Known composite families in preference order within each CJK category.
pub const COMPOSITE_FAMILIES: &[CompositeFamilySpec] = &[
    CompositeFamilySpec {
        primary: BUNSEN_MINCHO_PRIMARY,
        companions: &[BUNSEN_MINCHO_GJ],
        cjk_face: CjkFace::Mincho,
    },
    CompositeFamilySpec {
        primary: BUNSEN_MINCHO_SCREEN_PRIMARY,
        companions: &[BUNSEN_MINCHO_SCREEN_GJ],
        cjk_face: CjkFace::Mincho,
    },
    CompositeFamilySpec {
        primary: BUNSEN_KAGE_MINCHO_PRIMARY,
        companions: &[BUNSEN_KAGE_MINCHO_GJ, BUNSEN_KAGE_MINCHO_EX],
        cjk_face: CjkFace::Mincho,
    },
    CompositeFamilySpec {
        primary: BUNSEN_GOTHIC_PRIMARY,
        companions: &[BUNSEN_GOTHIC_GJ],
        cjk_face: CjkFace::Gothic,
    },
    CompositeFamilySpec {
        primary: BUNSEN_KAGE_GOTHIC_PRIMARY,
        companions: &[BUNSEN_KAGE_GOTHIC_GJ, BUNSEN_KAGE_GOTHIC_EX],
        cjk_face: CjkFace::Gothic,
    },
    CompositeFamilySpec {
        primary: IPAMJ_PRIMARY,
        companions: &[ACGJ_COMPANION],
        cjk_face: CjkFace::Mincho,
    },
];

/// Companion suffixes recognized inside multi-face `.otc`/`.ttc` collections,
/// ordered by fallback priority (GJ = 0 before EX = 1).
const COMPANION_SUFFIXES: &[(&str, u8)] = &[
    (" GJ Face", 0),
    (" GJ面", 0), // i18n-ok（OTC補助面の接尾辞）
    (" EX Face", 1),
    (" EX面", 1), // i18n-ok（OTC補助面の接尾辞）
];

/// Strip a known companion face suffix (`" GJ Face"`, `" GJ面"`, `" EX Face"`, `" EX面"`),
/// returning `(primary_base, priority)` where lower priority comes earlier in the fallback chain.
pub fn strip_companion_suffix(name: &str) -> Option<(&str, u8)> {
    let trimmed = name.trim();
    for &(suffix, priority) in COMPANION_SUFFIXES {
        if let Some(base) = strip_suffix_ignore_ascii_case(trimmed, suffix) {
            let base = base.trim_end();
            if !base.is_empty() {
                return Some((base, priority));
            }
        }
    }
    None
}

fn strip_suffix_ignore_ascii_case<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    if s.len() < suffix.len() {
        return None;
    }
    let split = s.len() - suffix.len();
    if !s.is_char_boundary(split) {
        return None;
    }
    let (head, tail) = s.split_at(split);
    tail.eq_ignore_ascii_case(suffix).then_some(head)
}

fn name_matches(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Find the static composite family specification whose primary matches `family`.
pub fn spec_for_primary(family: &str) -> Option<&'static CompositeFamilySpec> {
    COMPOSITE_FAMILIES
        .iter()
        .find(|spec| spec.primary.iter().any(|p| name_matches(p, family)))
}

/// Find the static composite family specification whose companion matches `family`.
pub fn spec_for_companion(family: &str) -> Option<&'static CompositeFamilySpec> {
    COMPOSITE_FAMILIES.iter().find(|spec| {
        spec.companions
            .iter()
            .any(|group| group.iter().any(|c| name_matches(c, family)))
    })
}

/// Static companion face groups for `primary` (empty if `primary` is not a known composite primary).
pub fn static_companion_groups(primary: &str) -> &'static [&'static [&'static str]] {
    spec_for_primary(primary).map_or(&[], |spec| spec.companions)
}

/// The GJ companion family names for `primary` (first companion group of a static spec,
/// plus any priority-0 companion discovered dynamically from the same OTC).
pub fn gj_companions_for_primary(primary: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |name: &str| {
        if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
        }
    };
    if let Some(spec) = spec_for_primary(primary)
        && let Some(gj_group) = spec.companions.first()
    {
        for &name in *gj_group {
            push_unique(name);
        }
    }
    for index in [late_opentype_index(), Some(system_opentype_index())].into_iter().flatten() {
        for (priority, group) in index.companion_groups_with_priority(primary) {
            if priority == 0 {
                for name in group {
                    push_unique(&name);
                }
            }
        }
    }
    out
}

/// All known primary (MJ) family names across Bunsen and IPAmj, in preference order.
pub fn all_mj_families() -> Vec<&'static str> {
    COMPOSITE_FAMILIES
        .iter()
        .flat_map(|spec| spec.primary.iter().copied())
        .collect()
}

/// All known GJ companion family names across Bunsen and Add Character_GJMincho, in preference order.
pub fn all_gj_families() -> Vec<&'static str> {
    COMPOSITE_FAMILIES
        .iter()
        .filter_map(|spec| spec.companions.first().copied())
        .flat_map(|group| group.iter().copied())
        .collect()
}

/// Whether `family` is a companion face (e.g. `文選明朝 GJ面`, `Bunsen Gothic GJ Face`,
/// `文選KAGE明朝 EX面`, or `Add Character_GJMincho`) whose primary family is also present
/// according to `primary_present`.
///
/// Used by the font picker (`font_list`) so a composite OTC or MJ+GJ pair appears as a single
/// family instead of exposing separate internal GJ/EX faces.
pub fn is_hidden_companion_with<F>(family: &str, primary_present: F) -> bool
where
    F: Fn(&str) -> bool,
{
    let family = family.trim();
    if family.is_empty() {
        return false;
    }
    // 1. Static known companion faces (Bunsen GJ/EX, Add Character_GJMincho).
    if let Some(spec) = spec_for_companion(family)
        && spec.primary.iter().any(|p| primary_present(p))
    {
        return true;
    }
    // 2. Dynamic same-OTC companion faces discovered by OpenTypeIndex.
    for index in [late_opentype_index(), Some(system_opentype_index())].into_iter().flatten() {
        if let Some(primaries) = index.primary_for_companion(family)
            && primaries.iter().any(|p| primary_present(p))
        {
            return true;
        }
    }
    // 3. Generic suffix match when the corresponding base family is directly present.
    if let Some((base, _)) = strip_companion_suffix(family)
        && primary_present(base)
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_known_companion_suffixes_with_gj_before_ex() {
        assert_eq!(strip_companion_suffix("Bunsen Mincho GJ Face"), Some(("Bunsen Mincho", 0)));
        assert_eq!(strip_companion_suffix("文選明朝 GJ面"), Some(("文選明朝", 0))); // i18n-ok（試験のフォント名）
        assert_eq!(strip_companion_suffix("Bunsen KAGE Gothic EX Face"), Some(("Bunsen KAGE Gothic", 1)));
        assert_eq!(strip_companion_suffix("文選KAGEゴシック EX面"), Some(("文選KAGEゴシック", 1))); // i18n-ok（試験のフォント名）
        assert_eq!(strip_companion_suffix("文選明朝"), None); // i18n-ok（試験のフォント名）
        assert_eq!(strip_companion_suffix("GJ Face"), None);
    }

    #[test]
    fn hides_companion_only_when_primary_is_present() {
        fn has<'a>(list: &'a [&'a str]) -> impl Fn(&str) -> bool + 'a {
            move |q: &str| list.iter().any(|n| n.eq_ignore_ascii_case(q))
        }
        let with_bunsen = ["文選明朝", "文選明朝 GJ面", "Bunsen Gothic", "Bunsen Gothic GJ Face"]; // i18n-ok（試験のフォント名）
        assert!(is_hidden_companion_with("文選明朝 GJ面", has(&with_bunsen))); // i18n-ok（試験のフォント名）
        assert!(is_hidden_companion_with("Bunsen Gothic GJ Face", has(&with_bunsen)));
        assert!(!is_hidden_companion_with("文選明朝", has(&with_bunsen))); // i18n-ok（試験のフォント名）
        assert!(!is_hidden_companion_with("Bunsen Gothic", has(&with_bunsen)));

        // Standalone companion without its primary stays visible.
        let gj_only = ["Add Character_GJMincho", "文選明朝 GJ面"]; // i18n-ok（試験のフォント名）
        assert!(!is_hidden_companion_with("Add Character_GJMincho", has(&gj_only)));
        assert!(!is_hidden_companion_with("文選明朝 GJ面", has(&gj_only))); // i18n-ok（試験のフォント名）

        // Custom OTC family suffix also hides when its primary is present.
        let custom = ["自治体明朝", "自治体明朝 GJ面"]; // i18n-ok（試験のフォント名）
        assert!(is_hidden_companion_with("自治体明朝 GJ面", has(&custom))); // i18n-ok（試験のフォント名）
    }
}
