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

    static FOUND: OnceLock<Mutex<HashMap<String, Option<PathBuf>>>> = OnceLock::new();
    static DATA: OnceLock<Mutex<HashMap<PathBuf, Arc<Vec<u8>>>>> = OnceLock::new();

    fn locate_cached(file: &str) -> Option<PathBuf> {
        let mut m = FOUND.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        m.entry(file.to_string()).or_insert_with(|| locate(file)).clone()
    }

    fn provide(q: &CjkFontQuery) -> Option<CjkFontFile> {
        let cands = candidates(q);
        let cand = pick(&cands, &|f| locate_cached(f).is_some())?;
        let path = locate_cached(cand.file)?;
        let mut m = DATA.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        let data = match m.get(&path) {
            Some(d) => d.clone(),
            None => {
                let d = Arc::new(std::fs::read(&path).ok()?);
                m.insert(path, d.clone());
                d
            }
        };
        Some((data, cand.index))
    }

    /// Whether the PC has the font file `file` (a file name in the list of `candidates`).
    pub fn file_is_installed(file: &str) -> bool {
        locate_cached(file).is_some()
    }

    /// Sets the function that finds the stand-in CJK font of `ibis-pdf` (the same every time: calling it again is harmless).
    pub fn install() {
        ibis_pdf::cjk_font::set_cjk_font_provider(Some(Arc::new(provide)));
    }
}

#[cfg(not(target_family = "wasm"))]
pub use desktop::{file_is_installed, install};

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
        }
    }

    /// The mincho and the gothic font file (BIZ UDMincho, BIZ UDGothic) the browser version got.
    pub fn set_web_fonts(mincho: Arc<Vec<u8>>, gothic: Arc<Vec<u8>>) {
        *FONTS.write().unwrap_or_else(|e| e.into_inner()) = Some((mincho, gothic));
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
        Some((if q.serif { mincho.clone() } else { gothic.clone() }, 0))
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
