// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The stand-in for a CJK CID font a PDF does not embed (#362): the font files of the PC (or the ones the app downloaded), chosen by the
//! character collection, mincho or gothic, bold. `ibis-pdf` has no file access (it runs in the browser too), so the function that finds the
//! font is set here, once, for the desktop app.
use ibis_pdf::cjk_font::{CjkCollection, CjkFontQuery};

/// A font file by its file name and the index of the font in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub file: &'static str,
    pub index: u32,
}

const fn c(file: &'static str, index: u32) -> Candidate {
    Candidate { file, index }
}

/// The candidates for `query`, the best first: the fonts of the app (BIZ UD, downloaded), 游, MS (Windows), Hiragino and the other fonts of macOS,
/// Noto CJK (Linux; in a .ttc the order is JP, KR, SC, TC, HK). A bold face first where the family has one.
pub fn candidates(q: &CjkFontQuery) -> Vec<Candidate> {
    use CjkCollection::*;
    let mut v: Vec<Candidate> = Vec::new();
    match (q.collection, q.serif) {
        (Japan1, true) => {
            if q.bold {
                v.extend([c("yumindb.ttf", 0), c("NotoSerifCJK-Bold.ttc", 0)]);
            }
            v.extend([
                c("BIZ-UDMinchoM.ttc", 0), c("BIZUDMincho-Regular.ttf", 0), c("yumin.ttf", 0), c("msmincho.ttc", 0),
                c("\u{30d2}\u{30e9}\u{30ae}\u{30ce}\u{660e}\u{671d} ProN.ttc", 0), c("HiraMinProN-W3.ttc", 0),
                c("NotoSerifCJK-Regular.ttc", 0), c("NotoSerifCJKjp-Regular.otf", 0),
            ]);
        }
        (Japan1, false) => {
            if q.bold {
                v.extend([c("BIZ-UDGothicB.ttc", 0), c("YuGothB.ttc", 0), c("\u{30d2}\u{30e9}\u{30ae}\u{30ce}\u{89d2}\u{30b4}\u{30b7}\u{30c3}\u{30af} W6.ttc", 0), c("NotoSansCJK-Bold.ttc", 0)]);
            }
            v.extend([
                c("BIZ-UDGothicR.ttc", 0), c("BIZUDGothic-Regular.ttf", 0), c("YuGothR.ttc", 0), c("msgothic.ttc", 0),
                c("\u{30d2}\u{30e9}\u{30ae}\u{30ce}\u{89d2}\u{30b4}\u{30b7}\u{30c3}\u{30af} W3.ttc", 0), c("HiraginoSans-W3.ttc", 0),
                c("NotoSansCJK-Regular.ttc", 0), c("NotoSansCJKjp-Regular.otf", 0),
            ]);
        }
        (GB1, true) => v.extend([c("simsun.ttc", 0), c("Songti.ttc", 0), c("NotoSerifCJK-Regular.ttc", 2), c("NotoSerifCJKsc-Regular.otf", 0)]),
        (GB1, false) => {
            if q.bold {
                v.push(c("msyhbd.ttc", 0));
            }
            v.extend([c("msyh.ttc", 0), c("PingFang.ttc", 0), c("NotoSansCJK-Regular.ttc", 2), c("NotoSansCJKsc-Regular.otf", 0)]);
        }
        (CNS1, true) => v.extend([c("mingliu.ttc", 0), c("Songti.ttc", 0), c("NotoSerifCJK-Regular.ttc", 3), c("NotoSerifCJKtc-Regular.otf", 0)]),
        (CNS1, false) => {
            if q.bold {
                v.push(c("msjhbd.ttc", 0));
            }
            v.extend([c("msjh.ttc", 0), c("PingFang.ttc", 0), c("NotoSansCJK-Regular.ttc", 3), c("NotoSansCJKtc-Regular.otf", 0)]);
        }
        (Korea1, true) => v.extend([c("batang.ttc", 0), c("AppleMyungjo.ttf", 0), c("NotoSerifCJK-Regular.ttc", 1), c("NotoSerifCJKkr-Regular.otf", 0)]),
        (Korea1, false) => {
            if q.bold {
                v.push(c("malgunbd.ttf", 0));
            }
            v.extend([c("malgun.ttf", 0), c("AppleSDGothicNeo.ttc", 0), c("NotoSansCJK-Regular.ttc", 1), c("NotoSansCJKkr-Regular.otf", 0)]);
        }
    }
    v
}

/// The first of `candidates` that `exists` accepts (the PC's fonts are looked up one by one: the first that is there is the one).
pub fn pick(candidates: &[Candidate], exists: &dyn Fn(&str) -> bool) -> Option<Candidate> {
    candidates.iter().copied().find(|cand| exists(cand.file))
}

/// The font `index` of `data` with its vertical glyphs in place of the horizontal ones (d-362-vert B): every character the font maps (`cmap`) goes to
/// the glyph its `vert` feature (OpenType's vertical alternates; `vrt2` where a font has no `vert`) substitutes, as a writer of vertical text does
/// (OpenType feature registry: "vert" is applied to all text set vertically). The interpreter finds a stand-in font's glyph by the character, so the
/// font it is given for a vertical CMap maps the characters to the vertical glyphs. `None` when the font has no vertical glyphs.
pub fn vertical_face(data: &[u8], index: u32) -> Option<Vec<u8>> {
    build_face(data, index, true).filter(|(_, vertical)| *vertical).map(|(font, _)| font)
}

/// The font with a `cmap` of its own: a format 12 subtable with the characters of the font's Unicode `cmap`s, the vertical glyphs in place of the horizontal ones
/// when `vertical`, and a format 14 subtable with the sequences of a kanji and a variation selector the Adobe-*-UCS2 maps have (#362,
/// `ibis_pdf::ucs2_base::variant_sequences`), each to the glyph the font has for it (its own format 14/15 / DMAP, as `skrifa::Font::charmap` reads it),
/// made vertical too: hayro-interpret 0.10 draws such a CID with the format 14's glyph. The second value says whether any glyph was replaced by a vertical one.
fn build_face(data: &[u8], index: u32, vertical: bool) -> Option<(Vec<u8>, bool)> {
    use skrifa::raw::tables::gsub::{SingleSubst, SubstitutionSubtables};
    use skrifa::raw::{FontRef, TableProvider as _};
    use skrifa::{GlyphId, Tag};
    let font_ref = FontRef::from_index(data, index).ok()?;
    let font = skrifa::Font::new(data.to_vec(), index)?;
    let gsub = font_ref.gsub().ok();
    let lookups_of = |tag: &[u8; 4]| {
        let target = Tag::new(tag);
        let mut v: Vec<u16> = gsub
            .as_ref()
            .and_then(|g| g.feature_list().ok())
            .map(|fl| {
                fl.feature_records()
                    .iter()
                    .filter(|rec| rec.feature_tag() == target)
                    .filter_map(|rec| rec.feature(fl.offset_data()).ok())
                    .flat_map(|feat| feat.lookup_list_indices().iter().map(|i| i.get()))
                    .collect()
            })
            .unwrap_or_default();
        v.sort_unstable();
        v.dedup();
        v
    };
    let mut lookups = if vertical { lookups_of(b"vert") } else { Vec::new() };
    if vertical && lookups.is_empty() {
        lookups = lookups_of(b"vrt2");
    }
    let lookup_list = gsub.as_ref().and_then(|g| g.lookup_list().ok());
    let substitute = |mut glyph: GlyphId| {
        let Some(ref list) = lookup_list else {
            return glyph;
        };
        for &i in &lookups {
            let Ok(lookup) = list.lookups().get(usize::from(i)) else { continue };
            let Ok(SubstitutionSubtables::Single(subtables)) = lookup.subtables() else { continue };
            for subtable in subtables.iter().flatten() {
                match subtable {
                    SingleSubst::Format1(s) => {
                        if s.coverage().ok().and_then(|c| c.get(glyph)).is_some() {
                            let next = (glyph.to_u32() as i32).wrapping_add(i32::from(s.delta_glyph_id())) as u16;
                            glyph = GlyphId::new(u32::from(next));
                            break;
                        }
                    }
                    SingleSubst::Format2(s) => {
                        if let Some(at) = s.coverage().ok().and_then(|c| c.get(glyph)) {
                            if let Some(sub) = s.substitute_glyph_ids().get(at as usize) {
                                glyph = GlyphId::from(sub.get());
                            }
                            break;
                        }
                    }
                    SingleSubst::Format3(s) => {
                        if s.coverage().ok().and_then(|c| c.get(glyph)).is_some() {
                            let next = (glyph.to_u32() as i32).wrapping_add(s.delta_glyph_id().to_i32()) as u32 & 0x00FF_FFFF;
                            glyph = GlyphId::new(next);
                            break;
                        }
                    }
                    SingleSubst::Format4(s) => {
                        if let Some(at) = s.coverage().ok().and_then(|c| c.get(glyph)) {
                            if let Some(sub) = s.substitute_glyph_ids().get(at as usize) {
                                glyph = GlyphId::from(sub.get());
                            }
                            break;
                        }
                    }
                }
            }
        }
        glyph
    };
    let charmap = font.charmap();
    let mut map = std::collections::BTreeMap::new();
    for (cp, g) in charmap.unicodes() {
        map.entry(cp).or_insert(g);
    }
    let mut vertical_changed = false;
    for g in map.values_mut() {
        let v = substitute(*g);
        vertical_changed |= v != *g;
        *g = v;
    }
    // The variants the font has (a format 14/15's non-default UVS: a glyph of their own), made vertical: by selector, then by kanji.
    let mut variants: std::collections::BTreeMap<u32, Vec<(u32, u32)>> = std::collections::BTreeMap::new();
    for &(base, selector) in ibis_pdf::ucs2_base::variant_sequences() {
        if let Some(g) = charmap.map_unicode_variant(base, selector) {
            // Only emit non-default entries when the variant glyph differs from the base glyph (or keep explicit UVS mapping).
            if Some(g) != charmap.map_unicode(base) {
                variants.entry(selector as u32).or_default().push((base as u32, substitute(g).to_u32()));
            }
        }
    }
    if !vertical_changed && variants.is_empty() {
        return None;
    }
    // cmap with one format 12 subtable (Windows, Unicode full repertoire): runs of characters whose glyphs follow on.
    let mut groups: Vec<(u32, u32, u32)> = Vec::new();
    for (&cp, &g) in &map {
        let gid = g.to_u32();
        match groups.last_mut() {
            Some((start, end, base_gid)) if *end + 1 == cp && *base_gid + (cp - *start) == gid => *end = cp,
            _ => groups.push((cp, cp, gid)),
        }
    }
    let needs_format15 = variants
        .values()
        .flat_map(|m| m.iter())
        .any(|(_, gid)| *gid > u32::from(u16::MAX));
    // limit-ok: one group per run of the font's own cmap (at most the 0x110000 code points), and the font is one of the PC's or the app's (`candidates`), not data of the PDF
    let mut cmap = Vec::with_capacity(36 + groups.len() * 12);
    // Two encoding records (OpenType cmap: platform 0 encoding 5 is format 14/15's, sorted before 3/10): UVS subtable after the format 12.
    let format12_len = 16 + groups.len() as u32 * 12;
    cmap.extend_from_slice(&[0, 0, 0, 2]);
    cmap.extend_from_slice(&[0, 0, 0, 5]);
    cmap.extend_from_slice(&(20 + format12_len).to_be_bytes());
    cmap.extend_from_slice(&[0, 3, 0, 10]);
    cmap.extend_from_slice(&20u32.to_be_bytes());
    cmap.extend_from_slice(&12u16.to_be_bytes());
    cmap.extend_from_slice(&0u16.to_be_bytes());
    cmap.extend_from_slice(&(16 + groups.len() as u32 * 12).to_be_bytes());
    cmap.extend_from_slice(&0u32.to_be_bytes());
    cmap.extend_from_slice(&(groups.len() as u32).to_be_bytes());
    for (start, end, gid) in groups {
        for v in [start, end, gid] {
            cmap.extend_from_slice(&v.to_be_bytes());
        }
    }
    // Format 14 (16-bit GID) or Format 15 (24-bit GID, ISO/IEC 14496-22:2026) UVS subtable.
    let header = 10 + 11 * variants.len() as u32;
    let mut records = Vec::new();
    let mut tables = Vec::new();
    for (selector, mappings) in &variants {
        records.extend_from_slice(&selector.to_be_bytes()[1..]);
        records.extend_from_slice(&0u32.to_be_bytes());
        records.extend_from_slice(&(header + tables.len() as u32).to_be_bytes());
        tables.extend_from_slice(&(mappings.len() as u32).to_be_bytes());
        for (base, glyph) in mappings {
            tables.extend_from_slice(&base.to_be_bytes()[1..]);
            if needs_format15 {
                tables.extend_from_slice(&glyph.to_be_bytes()[1..]);
            } else {
                tables.extend_from_slice(&(*glyph as u16).to_be_bytes());
            }
        }
    }
    let uvs_format: u16 = if needs_format15 { 15 } else { 14 };
    cmap.extend_from_slice(&uvs_format.to_be_bytes());
    cmap.extend_from_slice(&(header + tables.len() as u32).to_be_bytes());
    cmap.extend_from_slice(&(variants.len() as u32).to_be_bytes());
    cmap.extend_from_slice(&records);
    cmap.extend_from_slice(&tables);
    // The face's tables as they are, the cmap replaced (and DMAP omitted since it is already folded into cmap), in a font of its own.
    let version = font_ref.table_directory.sfnt_version().to_be_bytes();
    let mut tables: Vec<([u8; 4], &[u8])> = Vec::new();
    for record in font_ref.table_directory.table_records() {
        let tag = record.tag().to_be_bytes();
        if &tag == b"DMAP" {
            continue;
        }
        let offset = record.offset() as usize;
        let length = record.length() as usize;
        let body = if &tag == b"cmap" {
            &cmap[..]
        } else {
            data.get(offset..offset.checked_add(length)?)?
        };
        tables.push((tag, body));
    }
    tables.sort_by(|a, b| a.0.cmp(&b.0));
    let n = tables.len() as u16;
    let entry_selector = 15 - n.leading_zeros() as u16;
    let search_range = (1u16 << entry_selector) * 16;
    // limit-ok: the size of the font file read (the PC's or the app's font, not data of the PDF), with the new cmap in place of the old
    let mut out = Vec::with_capacity(data.len());
    out.extend_from_slice(&version);
    for v in [n, search_range, entry_selector, n * 16 - search_range] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    for (tag, body) in &tables {
        let mut sum = 0u32;
        for chunk in body.chunks(4) {
            let mut word = [0u8; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            sum = sum.wrapping_add(u32::from_be_bytes(word));
        }
        out.extend_from_slice(tag);
        out.extend_from_slice(&sum.to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        offset += body.len().div_ceil(4) * 4;
    }
    for (_, body) in &tables {
        out.extend_from_slice(body);
        out.resize(out.len().div_ceil(4) * 4, 0);
    }
    Some((out, vertical_changed))
}

/// Whether one of `queries` (the CJK fonts a PDF draws and does not embed) has none of its candidates where `exists` looks: its characters would not be drawn
/// (#362, the board's d-362-linux-nofont A: a Linux PC without Noto CJK; the viewer says so in its bar and offers the fonts' download).
pub fn any_missing(queries: &[CjkFontQuery], exists: &dyn Fn(&str) -> bool) -> bool {
    queries.iter().any(|q| pick(&candidates(q), exists).is_none())
}

#[cfg(not(target_family = "wasm"))]
mod desktop {
    use super::*;
    use ibis_pdf::cjk_font::CjkFontFile;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, OnceLock};

    /// The folders that hold fonts, by OS (the first that has the file wins).
    fn font_folders() -> Vec<PathBuf> {
        font_folders_for_os(std::env::consts::OS)
    }

    fn font_folders_for_os(os: &str) -> Vec<PathBuf> {
        let mut v = Vec::new();
        match os {
            "windows" => {
                if let Some(w) = std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot")) {
                    v.push(PathBuf::from(w).join("Fonts"));
                }
                if let Some(l) = std::env::var_os("LOCALAPPDATA") {
                    v.push(PathBuf::from(l).join("Microsoft").join("Windows").join("Fonts"));
                }
            }
            "macos" => {
                v.push("/System/Library/Fonts".into());
                v.push("/System/Library/Fonts/Supplemental".into());
                v.push("/Library/Fonts".into());
                if let Some(h) = std::env::var_os("HOME") {
                    v.push(PathBuf::from(h).join("Library").join("Fonts"));
                }
            }
            "android" => {
                v.push("/system/fonts".into());
                v.push("/product/fonts".into());
            }
            _ => {
                v.push("/usr/share/fonts".into());
                v.push("/usr/local/share/fonts".into());
                if let Some(h) = std::env::var_os("HOME") {
                    v.push(PathBuf::from(h).join(".local").join("share").join("fonts"));
                }
            }
        }
        v
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn android_font_folders_include_system_fonts() {
            let folders = font_folders_for_os("android");
            assert!(folders.contains(&PathBuf::from("/system/fonts")));
            assert!(folders.contains(&PathBuf::from("/product/fonts")));
        }
    }

    /// `file` in `dir`, or in a folder under it (Linux keeps fonts in a folder per package), at most 3 levels down.
    fn find_in(dir: &Path, file: &str, depth: u32) -> Option<PathBuf> {
        let direct = dir.join(file);
        if direct.is_file() {
            return Some(direct);
        }
        if depth == 0 || cfg!(windows) {
            return None;
        }
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            let p = entry.path();
            if p.is_dir() && let Some(found) = find_in(&p, file, depth - 1) {
                return Some(found);
            }
        }
        None
    }

    fn locate(file: &str) -> Option<PathBuf> {
        // The fonts the app downloaded (BIZ UD) come first for their own file names.
        if let Some(p) = ibis_office_base::app_data::downloaded_font_files().into_iter().find(|p| p.file_name().and_then(|n| n.to_str()) == Some(file)) {
            return Some(p);
        }
        font_folders().iter().find_map(|d| find_in(d, file, 3))
    }

    static FOUND: OnceLock<Mutex<(u64, HashMap<String, Option<PathBuf>>)>> = OnceLock::new();
    static DATA: OnceLock<Mutex<HashMap<PathBuf, Arc<Vec<u8>>>>> = OnceLock::new();
    /// The vertical fonts made (`vertical_face`), by the file and the index of the font in it (`None`: the font has no vertical glyphs).
    static VERTICAL: OnceLock<Mutex<HashMap<(PathBuf, u32), Option<Arc<Vec<u8>>>>>> = OnceLock::new();

    fn locate_cached(file: &str) -> Option<PathBuf> {
        let mut m = FOUND.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        // A font the app downloaded since (`fonts_generation` moves) is looked for again where it was not found.
        let generation = ibis_office_render::shape_view::fonts_generation();
        if m.0 != generation {
            m.0 = generation;
            m.1.retain(|_, found| found.is_some());
        }
        m.1.entry(file.to_string()).or_insert_with(|| locate(file)).clone()
    }

    /// The stand-in font's file as it is on the PC (its data, the index of the font in it, and where the file is).
    fn original(q: &CjkFontQuery) -> Option<(Arc<Vec<u8>>, u32, PathBuf)> {
        // The scenarios' PC with no CJK font draws none (`pretend_no_fonts`).
        if NO_FONTS.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let cands = candidates(q);
        let cand = pick(&cands, &|f| locate_cached(f).is_some())?;
        let path = locate_cached(cand.file)?;
        let mut m = DATA.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        let data = match m.get(&path) {
            Some(d) => d.clone(),
            None => {
                let d = Arc::new(std::fs::read(&path).ok()?);
                m.insert(path.clone(), d.clone());
                d
            }
        };
        Some((data, cand.index, path))
    }

    /// The font the interpreter draws with: the stand-in font as it is (its `cmap` format 14 has the kanji variants' glyphs), the vertical one for a vertical CMap.
    fn provide(q: &CjkFontQuery) -> Option<CjkFontFile> {
        let (data, index, path) = original(q)?;
        if q.vertical {
            let mut v = VERTICAL.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
            if let Some(vertical) = v.entry((path.clone(), index)).or_insert_with(|| super::vertical_face(&data, index).map(Arc::new)) {
                return Some((vertical.clone(), 0));
            }
        }
        Some((data, index))
    }

    /// The scenarios' PC with none of the CJK fonts (`pretend_no_fonts`): the information bar is shown whatever fonts the PC running them has.
    static NO_FONTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// For the scenarios: the PC is taken to have none of the CJK fonts of `candidates` (`file_is_installed` says no and none stands in), or the fonts it
    /// has again.
    #[doc(hidden)]
    pub fn pretend_no_fonts(on: bool) {
        NO_FONTS.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// For the tests: the font file data (and the index of the font in it) the viewer draws a CID font of `q` with.
    #[doc(hidden)]
    pub fn provided(q: &CjkFontQuery) -> Option<CjkFontFile> {
        provide(q)
    }

    /// For the tests: the stand-in font's file as it is on the PC, without the `cmap` made for the interpreter (the oracle of the glyphs it draws).
    #[doc(hidden)]
    pub fn provided_original(q: &CjkFontQuery) -> Option<(Arc<Vec<u8>>, u32)> {
        original(q).map(|(data, index, _)| (data, index))
    }

    /// Whether the PC has the font file `file` (a file name in the list of `candidates`).
    pub fn file_is_installed(file: &str) -> bool {
        !NO_FONTS.load(std::sync::atomic::Ordering::Relaxed) && locate_cached(file).is_some()
    }

    /// Sets the function that finds the stand-in CJK font of `ibis-pdf` (the same every time: calling it again is harmless).
    pub fn install() {
        ibis_pdf::cjk_font::set_cjk_font_provider(Some(Arc::new(provide)));
    }
}

#[cfg(not(target_family = "wasm"))]
pub use desktop::{file_is_installed, install, pretend_no_fonts, provided, provided_original};

/// In the browser, CJK fallback resolves uploaded/cached IndexedDB font files (matching `candidates`, including `.ttc` face indices),
/// Local Font Access faces per `(CjkCollection, serif)`, and downloaded BIZ UD (`set_web_fonts`).
#[cfg(target_family = "wasm")]
mod web {
    use super::{candidates, pick};
    use ibis_pdf::cjk_font::{CjkCollection, CjkFontFile, CjkFontQuery};
    use std::collections::HashMap;
    use std::sync::{Arc, OnceLock, RwLock};

    type RawFontEntry = (Arc<Vec<u8>>, u32);

    static FONTS: RwLock<Option<(Arc<Vec<u8>>, Arc<Vec<u8>>)>> = RwLock::new(None);
    static NAMED_FONTS: OnceLock<RwLock<HashMap<String, Arc<Vec<u8>>>>> = OnceLock::new();
    static COLLECTION_FONTS: OnceLock<RwLock<Vec<(CjkCollection, bool, RawFontEntry)>>> = OnceLock::new();

    fn named_map() -> &'static RwLock<HashMap<String, Arc<Vec<u8>>>> {
        NAMED_FONTS.get_or_init(Default::default)
    }

    fn collection_list() -> &'static RwLock<Vec<(CjkCollection, bool, RawFontEntry)>> {
        COLLECTION_FONTS.get_or_init(Default::default)
    }

    fn make_query(collection: CjkCollection, serif: bool) -> CjkFontQuery {
        CjkFontQuery {
            name: String::new(),
            collection,
            serif,
            bold: false,
            italic: false,
            vertical: false,
        }
    }

    /// Their vertical fonts (`vertical_face`), made when a vertical font asks: mincho, gothic.
    static VERTICAL: RwLock<[Option<Option<Arc<Vec<u8>>>>; 2]> = RwLock::new([None, None]);

    /// The mincho and the gothic font file (BIZ UDMincho, BIZ UDGothic) the browser version got.
    pub fn set_web_fonts(mincho: Arc<Vec<u8>>, gothic: Arc<Vec<u8>>) {
        *FONTS.write().unwrap_or_else(|e| e.into_inner()) = Some((mincho, gothic));
        *VERTICAL.write().unwrap_or_else(|e| e.into_inner()) = [None, None];
    }

    /// Register a persisted/uploaded font file by its basename (`NotoSansCJK-Regular.ttc`, `simsun.ttc`, `malgun.ttf`, ...).
    pub fn register_web_font_file(file: &str, bytes: Arc<Vec<u8>>) {
        named_map()
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(file.to_ascii_lowercase(), bytes);
    }

    /// Register a collection-specific font face obtained via Local Font Access (`queryLocalFonts`).
    pub fn set_web_collection_font(collection: CjkCollection, serif: bool, bytes: Arc<Vec<u8>>, index: u32) {
        let mut cols = collection_list().write().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = cols.iter_mut().find(|(c, s, _)| *c == collection && *s == serif) {
            slot.2 = (bytes, index);
        } else {
            cols.push((collection, serif, (bytes, index)));
        }
    }

    pub fn has_web_collection_font(collection: CjkCollection, serif: bool) -> bool {
        let q = make_query(collection, serif);
        let named = named_map().read().unwrap_or_else(|e| e.into_inner());
        if pick(&candidates(&q), &|f| named.contains_key(&f.to_ascii_lowercase())).is_some() {
            return true;
        }
        drop(named);
        let cols = collection_list().read().unwrap_or_else(|e| e.into_inner());
        if cols.iter().any(|(c, s, _)| *c == collection && *s == serif) {
            return true;
        }
        drop(cols);
        collection == CjkCollection::Japan1 && web_fonts_ready()
    }

    pub fn web_fonts_ready() -> bool {
        FONTS.read().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    pub fn web_file_is_installed(file: &str) -> bool {
        named_map()
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&file.to_ascii_lowercase())
    }

    fn resolve_raw(q: &CjkFontQuery) -> Option<RawFontEntry> {
        {
            let named = named_map().read().unwrap_or_else(|e| e.into_inner());
            let cands = candidates(q);
            if let Some(cand) = pick(&cands, &|f| named.contains_key(&f.to_ascii_lowercase()))
                && let Some(data) = named.get(&cand.file.to_ascii_lowercase())
            {
                return Some((data.clone(), cand.index));
            }
        }
        {
            let cols = collection_list().read().unwrap_or_else(|e| e.into_inner());
            if let Some((_, _, found)) = cols
                .iter()
                .find(|(c, s, _)| *c == q.collection && *s == q.serif)
                .or_else(|| cols.iter().find(|(c, s, _)| *c == q.collection && *s == !q.serif))
            {
                return Some(found.clone());
            }
        }
        let fonts = FONTS.read().unwrap_or_else(|e| e.into_inner());
        let (mincho, gothic) = fonts.as_ref()?;
        let data = if q.serif { mincho.clone() } else { gothic.clone() };
        if q.vertical {
            let mut v = VERTICAL.write().unwrap_or_else(|e| e.into_inner());
            if let Some(vertical) = v[usize::from(!q.serif)].get_or_insert_with(|| super::vertical_face(&data, 0).map(Arc::new)) {
                return Some((vertical.clone(), 0));
            }
        }
        Some((data, 0))
    }

    pub fn resolve_web_fallback(collection: Option<CjkCollection>, serif: bool) -> Option<RawFontEntry> {
        let col = collection.unwrap_or(CjkCollection::Japan1);
        resolve_raw(&make_query(col, serif))
    }

    fn provide(q: &CjkFontQuery) -> Option<CjkFontFile> {
        let (data, idx) = resolve_raw(q)?;
        Some((data, idx))
    }

    pub fn install() {
        ibis_pdf::cjk_font::set_cjk_font_provider(Some(Arc::new(provide)));
    }
}

#[cfg(target_family = "wasm")]
pub use web::{
    has_web_collection_font, install, register_web_font_file, resolve_web_fallback,
    set_web_collection_font, set_web_fonts, web_fonts_ready,
};

#[cfg(target_family = "wasm")]
pub fn file_is_installed(file: &str) -> bool {
    web::web_file_is_installed(file)
}

/// Whether the PDF draws a CJK CID font it does not embed and the PC has no font for it (the desktop app's files and the ones it downloaded; the browser
/// version fetches BIZ UD for itself and says nothing).
pub fn missing_font(bytes: &[u8]) -> bool {
    if cfg!(target_family = "wasm") {
        return false;
    }
    let Ok(container) = ibis_pdf::PdfContainer::from_bytes(bytes.to_vec()) else { return false };
    any_missing(&ibis_pdf::cjk_font::FontScan::of(&container).queries(), &file_is_installed)
}

/// Whether the PDF draws a Japanese CID font it does not embed (the browser version fetches BIZ UD for it before the page is drawn).
pub fn needs_japanese_font(bytes: &[u8]) -> bool {
    let Ok(container) = ibis_pdf::PdfContainer::from_bytes(bytes.to_vec()) else { return false };
    ibis_pdf::cjk_font::FontScan::of(&container).queries().iter().any(|q| q.collection == CjkCollection::Japan1)
}

/// All unembedded CJK CID `(collection, serif)` pairs required by `bytes`.
pub fn required_cjk_queries(bytes: &[u8]) -> Vec<CjkFontQuery> {
    let Ok(container) = ibis_pdf::PdfContainer::from_bytes(bytes.to_vec()) else {
        return Vec::new();
    };
    ibis_pdf::cjk_font::FontScan::of(&container).queries().to_vec()
}
