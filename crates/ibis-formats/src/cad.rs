// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure-Rust 2D CAD reader and SVG/Markdown exporter for Japanese public-sector
//! electronic delivery formats: DXF, SXF (`.sfc` / `.p21`), and Jw_cad (`.jww`).

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::{Error, Opened};

mod p21;

#[derive(Clone, Debug, PartialEq)]
pub enum CadEntity {
    Line {
        layer: String,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Circle {
        layer: String,
        cx: f64,
        cy: f64,
        r: f64,
    },
    Arc {
        layer: String,
        cx: f64,
        cy: f64,
        r: f64,
        start_deg: f64,
        end_deg: f64,
    },
    Polyline {
        layer: String,
        points: Vec<(f64, f64)>,
        closed: bool,
    },
    Text {
        layer: String,
        x: f64,
        y: f64,
        height: f64,
        text: String,
    },
}

#[derive(Clone, Debug)]
pub struct CadAttachment {
    pub name: String,
    pub kind: String,
    pub bytes: usize,
    pub dimensions: Option<(u32, u32)>,
    pub summary_lines: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct CadDrawing {
    pub format: String,
    pub title: String,
    pub entities: Vec<CadEntity>,
    pub layers: BTreeSet<String>,
    pub skipped_items: usize,
    pub attachments: Vec<CadAttachment>,
    pub unresolved_attachments: Vec<String>,
    pub unsupported_elements: BTreeSet<String>,
}

pub fn is_jww(data: &[u8]) -> bool {
    data.starts_with(b"JwwData.")
}

pub fn is_sxf_p21(data: &[u8]) -> bool {
    let head = decode_cad_text(&data[..data.len().min(2048)]).to_ascii_lowercase();
    head.contains("iso-10303-21;")
        && !head.contains("feature_mode")
        && (head.contains("ap202") || head.contains("sxf") || head.contains("scadec"))
}

pub fn is_sxf_sfc(data: &[u8]) -> bool {
    let head = decode_cad_text(&data[..data.len().min(4096)]).to_ascii_lowercase();
    if head.contains("ap202_mode") {
        return false;
    }
    head.contains("scadec") && head.contains("feature_mode")
        || head.contains("sxf")
            && (head.contains("drawing_sheet_feature")
                || head.contains("line_feature")
                || head.contains("scadec"))
}

pub fn is_dxf(data: &[u8]) -> bool {
    let head = decode_cad_text(&data[..data.len().min(4096)]);
    head.contains("SECTION") && (head.contains("ENTITIES") || head.contains("HEADER"))
}

pub fn is_sxf_archive(data: &[u8]) -> bool {
    if !(data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06")) {
        return false;
    }
    let Ok(archive) = ibis_ooxml::zip::Archive::new(data.into()) else {
        return false;
    };
    archive.entries().iter().any(|entry| {
        let lower = entry.name.to_ascii_lowercase();
        !entry.name.ends_with('/') && (lower.ends_with(".p21") || lower.ends_with(".sfc"))
    })
}

pub fn is_cad(data: &[u8]) -> bool {
    is_jww(data) || is_sxf_sfc(data) || is_sxf_p21(data) || is_dxf(data) || is_sxf_archive(data)
}

fn decode_cad_text(data: &[u8]) -> String {
    match std::str::from_utf8(data) {
        Ok(s) => s.strip_prefix('\u{FEFF}').unwrap_or(s).to_string(),
        Err(_) => {
            let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(data);
            cow.into_owned()
        }
    }
}

pub fn parse(data: &[u8]) -> Result<CadDrawing, Error> {
    if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") {
        return parse_sxf_archive(data);
    }
    if is_jww(data) {
        return Ok(parse_jww(data)?);
    }
    // An AP202 header can contain the same SCADEC/SXF strings as SFC.
    if is_sxf_p21(data)
        && decode_cad_text(&data[..data.len().min(2048)]).to_ascii_lowercase().contains("ap202_mode")
    {
        return Ok(parse_sxf_p21(&decode_cad_text(data)));
    }
    if is_sxf_sfc(data) {
        return Ok(parse_sxf_sfc(&decode_cad_text(data)));
    }
    if is_sxf_p21(data) {
        return Ok(parse_sxf_p21(&decode_cad_text(data)));
    }
    if is_dxf(data) {
        return Ok(parse_dxf(&decode_cad_text(data)));
    }
    Err(Error::new("unsupported CAD format (expected DXF, SXF .sfc/.p21/.sfz/.p2z, or Jw_cad .jww)"))
}

fn normalize_zip_path(base_dir: &str, rel: &str) -> String {
    let cleaned = rel.trim().replace('\\', "/");
    let combined = if cleaned.starts_with('/') || base_dir.is_empty() {
        cleaned.trim_start_matches('/').to_string()
    } else {
        format!("{base_dir}/{cleaned}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Most SAF / image references followed in one P2Z/SFZ archive (drawing and SAF files together).
const MAX_SXF_REFERENCES: usize = 1024;
/// Largest declared (expanded) size of one entry read from a P2Z/SFZ archive.
const MAX_SXF_ENTRY_BYTES: usize = 256 * 1024 * 1024;
/// Largest total expanded size of the SAF / image attachments read from one archive.
const MAX_SXF_ATTACHMENT_TOTAL_BYTES: usize = 512 * 1024 * 1024;

fn extract_sxf_references(text: &str) -> Vec<String> {
    const EXTS: &[&str] = &[".saf", ".tif", ".tiff", ".jpg", ".jpeg", ".png", ".bmp"];
    let mut refs = Vec::new();
    // Deduplicate case-insensitively through a set: a linear scan per token is quadratic, and a crafted drawing with many
    // distinct names would stall the preview.
    let mut seen = HashSet::new();
    for token in text.split(|c: char| matches!(c, '\'' | '"' | ',' | '(' | ')' | ';' | '=' | '\r' | '\n' | '\t' | ' ')) {
        let trimmed = token.trim();
        if trimmed.is_empty() || trimmed.len() > 260 {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if EXTS.iter().any(|ext| lower.ends_with(ext)) && seen.insert(lower) {
            refs.push(trimmed.to_string());
            if refs.len() >= MAX_SXF_REFERENCES {
                break;
            }
        }
    }
    refs
}

/// Entry names of an archive, looked up exactly or case-insensitively (first entry wins, as a linear scan would).
struct ZipNameIndex {
    exact: HashSet<String>,
    folded: HashMap<String, String>,
}

impl ZipNameIndex {
    fn new(names: &[String]) -> Self {
        let mut folded = HashMap::new();
        for name in names {
            folded.entry(name.to_ascii_lowercase()).or_insert_with(|| name.clone());
        }
        Self { exact: names.iter().cloned().collect(), folded }
    }

    fn find(&self, target: &str) -> Option<String> {
        if self.exact.contains(target) {
            return Some(target.to_string());
        }
        self.folded.get(&target.to_ascii_lowercase()).cloned()
    }
}

fn parse_sxf_archive(data: &[u8]) -> Result<CadDrawing, Error> {
    let archive = ibis_ooxml::zip::Archive::new(data.into())
        .map_err(|e| Error::new(format!("SXF P2Z/SFZ ZIP アーカイブの読み込みに失敗しました: {e}")))?;
    let all_names: Vec<String> = archive
        .entries()
        .iter()
        .filter(|e| !e.name.ends_with('/'))
        .map(|e| e.name.clone())
        .collect();
    let drawings: Vec<String> = all_names
        .iter()
        .filter(|n| {
            let lower = n.to_ascii_lowercase();
            lower.ends_with(".p21") || lower.ends_with(".sfc")
        })
        .cloned()
        .collect();
    if drawings.is_empty() {
        return Err(Error::new(
            "P2Z/SFZ アーカイブ内に .p21 または .sfc 図面ファイルが見つかりません",
        ));
    }
    if drawings.len() > 1 {
        return Err(Error::new(format!(
            "P2Z/SFZ アーカイブ内に複数の図面ファイル ({}) が含まれています（1件のみ対応）",
            drawings.len()
        )));
    }
    let drawing_entry_name = &drawings[0];
    let drawing_entry = archive
        .entries()
        .iter()
        .find(|e| e.name == *drawing_entry_name)
        .ok_or_else(|| Error::new(format!("{drawing_entry_name} の読み込みに失敗しました")))?;
    // The declared size is what the entry expands to (up to 4 GiB from a few MiB of deflate): refuse it before expanding.
    if drawing_entry.size > MAX_SXF_ENTRY_BYTES {
        return Err(Error::new(format!(
            "{drawing_entry_name} は展開後のサイズが上限 ({} MiB) を超えています",
            MAX_SXF_ENTRY_BYTES / (1024 * 1024)
        )));
    }
    let drawing_bytes = archive
        .read(drawing_entry)
        .map_err(|e| Error::new(format!("{drawing_entry_name} の読み込みに失敗しました: {e}")))?;
    let drawing_text = decode_cad_text(&drawing_bytes);
    let is_p21 = drawing_entry_name.to_ascii_lowercase().ends_with(".p21");
    let mut drawing = if is_p21 {
        let mut d = parse_sxf_p21(&drawing_text);
        d.format = "SXF (.p2z / .p21)".into();
        d
    } else {
        let mut d = parse_sxf_sfc(&drawing_text);
        d.format = "SXF (.sfz / .sfc)".into();
        d
    };

    let base_dir = drawing_entry_name
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("");

    let names = ZipNameIndex::new(&all_names);
    let mut queue: Vec<(String, String)> = extract_sxf_references(&drawing_text)
        .into_iter()
        .map(|r| (r, base_dir.to_string()))
        .collect();
    // (lower-case reference, folder) pairs already queued, and lower-case resolved paths, so each check is a lookup.
    let mut queued: HashSet<(String, String)> =
        queue.iter().map(|(q, dir)| (q.to_ascii_lowercase(), dir.clone())).collect();
    let queued_paths: HashSet<String> = queue
        .iter()
        .map(|(q, dir)| normalize_zip_path(dir, q).to_ascii_lowercase())
        .collect();
    for name in &all_names {
        if queue.len() >= MAX_SXF_REFERENCES {
            break;
        }
        if name.to_ascii_lowercase().ends_with(".saf")
            && !queued_paths.contains(&name.to_ascii_lowercase())
        {
            queued.insert((name.to_ascii_lowercase(), String::new()));
            queue.push((name.clone(), String::new()));
        }
    }

    let mut seen_entries = BTreeSet::new();
    let mut attachment_bytes = 0usize;
    let mut idx = 0usize;
    while idx < queue.len() {
        let (raw_ref, origin_dir) = queue[idx].clone();
        idx += 1;
        let normalized_origin = normalize_zip_path(&origin_dir, &raw_ref);
        let normalized_base = normalize_zip_path(base_dir, &raw_ref);
        let resolved = names
            .find(&normalized_origin)
            .or_else(|| names.find(&normalized_base))
            .or_else(|| names.find(raw_ref.trim_start_matches("./")));
        let Some(entry_name) = resolved else {
            if !drawing.unresolved_attachments.contains(&raw_ref) {
                drawing.unresolved_attachments.push(raw_ref);
            }
            continue;
        };
        if !seen_entries.insert(entry_name.clone()) {
            continue;
        }
        let Some(zip_entry) = archive.entries().iter().find(|e| e.name == entry_name) else {
            drawing.unresolved_attachments.push(raw_ref);
            continue;
        };
        // Skip (as unresolved) attachments that would expand past the per-entry or per-archive budget.
        if zip_entry.size > MAX_SXF_ENTRY_BYTES
            || attachment_bytes.saturating_add(zip_entry.size) > MAX_SXF_ATTACHMENT_TOTAL_BYTES
        {
            drawing.unresolved_attachments.push(raw_ref);
            continue;
        }
        attachment_bytes += zip_entry.size;
        let Ok(bytes) = archive.read(zip_entry) else {
            drawing.unresolved_attachments.push(raw_ref);
            continue;
        };
        let lower = entry_name.to_ascii_lowercase();
        if lower.ends_with(".saf") {
            let saf_text = decode_cad_text(&bytes);
            let saf_dir = entry_name
                .rsplit_once('/')
                .map(|(dir, _)| dir.to_string())
                .unwrap_or_default();
            for sub_ref in extract_sxf_references(&saf_text) {
                if queue.len() >= MAX_SXF_REFERENCES {
                    break;
                }
                if queued.insert((sub_ref.to_ascii_lowercase(), saf_dir.clone())) {
                    queue.push((sub_ref, saf_dir.clone()));
                }
            }
            let summary_lines: Vec<String> = saf_text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .take(30)
                .map(str::to_owned)
                .collect();
            drawing.attachments.push(CadAttachment {
                name: entry_name,
                kind: "SAF".into(),
                bytes: bytes.len(),
                dimensions: None,
                summary_lines,
            });
        } else {
            // Only the header is read for the size: decoding the whole picture is not needed (and a crafted one is large).
            let dimensions = image::ImageReader::new(std::io::Cursor::new(&bytes))
                .with_guessed_format()
                .ok()
                .and_then(|reader| reader.into_dimensions().ok());
            drawing.attachments.push(CadAttachment {
                name: entry_name,
                kind: "Image".into(),
                bytes: bytes.len(),
                dimensions,
                summary_lines: Vec::new(),
            });
        }
    }

    Ok(drawing)
}

fn read_jww_cstring(data: &[u8], pos: usize) -> Option<(usize, &[u8])> {
    let b0 = *data.get(pos)?;
    if b0 == 0xff {
        if pos + 3 > data.len() {
            return None;
        }
        let n = u16::from_le_bytes([data[pos + 1], data[pos + 2]]) as usize;
        if pos + 3 + n > data.len() {
            return None;
        }
        Some((pos + 3 + n, &data[pos + 3..pos + 3 + n]))
    } else {
        let n = b0 as usize;
        if pos + 1 + n > data.len() {
            return None;
        }
        Some((pos + 1 + n, &data[pos + 1..pos + 1 + n]))
    }
}

fn jww_f64(data: &[u8], pos: usize) -> f64 {
    f64::from_le_bytes(data[pos..pos + 8].try_into().unwrap_or([0; 8]))
}

fn parse_jww(data: &[u8]) -> Result<CadDrawing, Error> {
    if data.len() < 12 {
        return Err(Error::new("truncated Jw_cad .jww file"));
    }
    let version = u32::from_le_bytes(data[8..12].try_into().unwrap());
    let mut drawing = CadDrawing {
        format: format!("Jw_cad (.jww, version {version})"),
        title: "Jw_cad Drawing".into(),
        ..Default::default()
    };

    let mut i = 12usize;
    let Some((next_i, memo_bytes)) = read_jww_cstring(data, i) else {
        return Ok(drawing);
    };
    let (memo_cow, _, _) = encoding_rs::SHIFT_JIS.decode(memo_bytes);
    let memo = memo_cow.trim().to_string();
    if !memo.is_empty() {
        drawing.title = memo;
    }
    i = next_i;

    // Skip JWW variable-length header up to entity count
    let skip_header = (|| -> Option<usize> {
        let mut p = i.checked_add(8)?; // m_nZumen
        for _ in 0..16 {
            p = p.checked_add(20 + 16 * 8)?;
        }
        p = p.checked_add(14 * 4 + 100)?;
        for _ in 0..16 {
            for _ in 0..16 {
                p = read_jww_cstring(data, p)?.0;
            }
        }
        for _ in 0..16 {
            p = read_jww_cstring(data, p)?.0;
        }
        p = p.checked_add(96)?;
        if version >= 300 {
            p = p.checked_add(8 * 28 + 44 + 12)?;
        } else {
            p = p.checked_add(4 * 24)?;
        }
        p = p.checked_add(10 * 8 + 8 + 10 * 8 + 10 * 16 + 8 * 16 + 5 * 20 + 4 * 16 + 144)?;
        p = p.checked_add(257 * 8)?;
        for _ in 0..257 {
            p = read_jww_cstring(data, p)?.0;
            p = p.checked_add(16)?;
        }
        p = p.checked_add(33 * 16)?;
        for _ in 0..33 {
            p = read_jww_cstring(data, p)?.0;
            p = p.checked_add(4 + 10 * 8)?;
        }
        p = p.checked_add(10 * 28 + 100)?;
        Some(p)
    })();

    let Some(mut p) = skip_header else {
        return Ok(drawing);
    };
    if p + 2 > data.len() {
        return Ok(drawing);
    }

    let cnt16 = u16::from_le_bytes([data[p], data[p + 1]]);
    let n_ent = if cnt16 == 0xFFFF {
        if p + 6 > data.len() {
            return Ok(drawing);
        }
        let n = u32::from_le_bytes(data[p + 2..p + 6].try_into().unwrap()) as usize;
        p += 6;
        n
    } else {
        p += 2;
        cnt16 as usize
    };

    let mut classes: Vec<String> = Vec::new();
    let mut id_map: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    let mut next_class_id = 0usize;

    for no in 1..=n_ent {
        if p + 2 > data.len() {
            break;
        }
        let tag = u16::from_le_bytes([data[p], data[p + 1]]);
        let cname = if tag == 0xFFFF {
            if p + 6 > data.len() {
                break;
            }
            let nlen = u16::from_le_bytes([data[p + 4], data[p + 5]]) as usize;
            if p + 6 + nlen > data.len() {
                break;
            }
            let name = String::from_utf8_lossy(&data[p + 6..p + 6 + nlen]).into_owned();
            p += 6 + nlen;
            let idx = classes.len();
            classes.push(name);
            id_map.insert(no + next_class_id, idx);
            next_class_id += 1;
            classes[idx].as_str()
        } else if tag == 0x7FFF {
            if p + 6 > data.len() {
                break;
            }
            let cid = (u32::from_le_bytes(data[p + 2..p + 6].try_into().unwrap()) & 0x7FFF_FFFF) as usize;
            p += 6;
            let Some(&idx) = id_map.get(&cid) else { break };
            classes[idx].as_str()
        } else {
            let cid = (tag & 0x7FFF) as usize;
            p += 2;
            let Some(&idx) = id_map.get(&cid) else { break };
            classes[idx].as_str()
        };

        if p + 15 > data.len() {
            break;
        }
        let ly = u16::from_le_bytes([data[p + 9], data[p + 10]]);
        let lg = u16::from_le_bytes([data[p + 11], data[p + 12]]);
        let layer = format!("G{lg:X}-L{ly:X}");
        drawing.layers.insert(layer.clone());

        match cname {
            "CDataSen" => {
                if p + 47 > data.len() {
                    break;
                }
                let x1 = jww_f64(data, p + 15);
                let y1 = jww_f64(data, p + 23);
                let x2 = jww_f64(data, p + 31);
                let y2 = jww_f64(data, p + 39);
                drawing.entities.push(CadEntity::Line {
                    layer,
                    x1,
                    y1,
                    x2,
                    y2,
                });
                p += 47;
            }
            "CDataEnko" => {
                if p + 75 > data.len() {
                    break;
                }
                let cx = jww_f64(data, p + 15);
                let cy = jww_f64(data, p + 23);
                let r = jww_f64(data, p + 31).abs();
                let start_rad = jww_f64(data, p + 39);
                let sweep_rad = jww_f64(data, p + 47);
                let zenen = u32::from_le_bytes(data[p + 71..p + 75].try_into().unwrap());
                if zenen != 0 || sweep_rad.abs() >= std::f64::consts::TAU - 1e-4 {
                    drawing.entities.push(CadEntity::Circle { layer, cx, cy, r });
                } else {
                    drawing.entities.push(CadEntity::Arc {
                        layer,
                        cx,
                        cy,
                        r,
                        start_deg: start_rad.to_degrees(),
                        end_deg: (start_rad + sweep_rad).to_degrees(),
                    });
                }
                p += 75;
            }
            "CDataMoji" => {
                if p + 84 > data.len() {
                    break;
                }
                let x = jww_f64(data, p + 15);
                let y = jww_f64(data, p + 23);
                let height = jww_f64(data, p + 59).abs().max(1.5);
                let Some((p_font, _)) = read_jww_cstring(data, p + 83) else {
                    break;
                };
                let Some((p_end, text_bytes)) = read_jww_cstring(data, p_font) else {
                    break;
                };
                let (txt_cow, _, _) = encoding_rs::SHIFT_JIS.decode(text_bytes);
                let text = txt_cow.trim().to_string();
                if !text.is_empty() {
                    drawing.entities.push(CadEntity::Text {
                        layer,
                        x,
                        y,
                        height,
                        text,
                    });
                }
                p = p_end;
            }
            "CDataSolid" => {
                let sz = if data[p + 5] == 10 { 83 } else { 79 };
                if p + sz > data.len() {
                    break;
                }
                let points = vec![
                    (jww_f64(data, p + 15), jww_f64(data, p + 23)),
                    (jww_f64(data, p + 31), jww_f64(data, p + 39)),
                    (jww_f64(data, p + 47), jww_f64(data, p + 55)),
                    (jww_f64(data, p + 63), jww_f64(data, p + 71)),
                ];
                drawing.entities.push(CadEntity::Polyline {
                    layer,
                    points,
                    closed: true,
                });
                p += sz;
            }
            "CDataTen" => {
                let sz = if data[p + 4] == 100 { 55 } else { 35 };
                if p + sz > data.len() {
                    break;
                }
                let cx = jww_f64(data, p + 15);
                let cy = jww_f64(data, p + 23);
                drawing.entities.push(CadEntity::Circle {
                    layer: layer.clone(),
                    cx,
                    cy,
                    r: 0.5,
                });
                p += sz;
            }
            "CDataSunpou" => {
                if p + 146 > data.len() {
                    break;
                }
                let x1 = jww_f64(data, p + 15);
                let y1 = jww_f64(data, p + 23);
                let x2 = jww_f64(data, p + 31);
                let y2 = jww_f64(data, p + 39);
                drawing.entities.push(CadEntity::Line {
                    layer: layer.clone(),
                    x1,
                    y1,
                    x2,
                    y2,
                });
                let Some((p_font, _)) = read_jww_cstring(data, p + 145) else {
                    break;
                };
                let Some((p_end, text_bytes)) = read_jww_cstring(data, p_font) else {
                    break;
                };
                let (txt_cow, _, _) = encoding_rs::SHIFT_JIS.decode(text_bytes);
                let text = txt_cow.trim().to_string();
                if !text.is_empty() {
                    drawing.entities.push(CadEntity::Text {
                        layer: layer.clone(),
                        x: (x1 + x2) * 0.5,
                        y: (y1 + y2) * 0.5,
                        height: 3.0,
                        text,
                    });
                }
                p = p_end.saturating_add(236);
            }
            "CDataBlock" => {
                if p + 59 > data.len() {
                    break;
                }
                p += 59;
            }
            _ => break,
        }
    }

    Ok(drawing)
}

fn parse_sxf_p21(text: &str) -> CadDrawing {
    p21::parse(text)
}

/// Reads the feature comments written as `#number = name(arguments)`, as
/// well as bare features used by simpler exporters.
fn sfc_feature(line: &str) -> Option<(&str, Vec<String>, bool)> {
    let line = line.trim();
    let (record, numbered) = if let Some(number) = line.strip_prefix('#') {
        let (id, record) = number.split_once('=')?;
        id.trim().parse::<u32>().ok()?;
        (record.trim(), true)
    } else {
        (line, false)
    };
    let (name, arguments) = record.split_once('(')?;
    let arguments = arguments
        .trim_end_matches(';')
        .trim_end()
        .strip_suffix(')')?;
    if !name.trim_end().ends_with("_feature") {
        return None;
    }
    Some((name.trim_end(), split_sfc_args(arguments), numbered))
}

fn sfc_number(value: &str) -> Option<f64> {
    let number = unquote(value).parse::<f64>().ok()?;
    number.is_finite().then_some(number)
}

fn sfc_points(x: &str, y: &str, count: &str) -> Option<Vec<(f64, f64)>> {
    let count: usize = unquote(count).parse().ok()?;
    let coordinates = |text: &str| {
        let text = unquote(text);
        text.strip_prefix('(')?
            .strip_suffix(')')?
            .split(',')
            .map(sfc_number)
            .collect::<Option<Vec<_>>>()
    };
    let x = coordinates(x)?;
    let y = coordinates(y)?;
    (count >= 2 && x.len() == count && y.len() == count).then(|| x.into_iter().zip(y).collect())
}

fn sfc_geometry(kind: &str, args: &[String], layer: String) -> Option<CadEntity> {
    let number = |i: usize| sfc_number(args.get(i)?);
    Some(match kind {
        "line_feature" => CadEntity::Line {
            layer,
            x1: number(4)?,
            y1: number(5)?,
            x2: number(6)?,
            y2: number(7)?,
        },
        "circle_feature" => CadEntity::Circle {
            layer,
            cx: number(4)?,
            cy: number(5)?,
            r: number(6)?,
        },
        "arc_feature" => {
            let (mut start_deg, mut end_deg) = (number(8)?, number(9)?);
            if number(7)? == 1.0 {
                std::mem::swap(&mut start_deg, &mut end_deg);
            }
            CadEntity::Arc {
                layer,
                cx: number(4)?,
                cy: number(5)?,
                r: number(6)?,
                start_deg,
                end_deg,
            }
        }
        "polyline_feature" => {
            let points = sfc_points(args.get(5)?, args.get(6)?, args.get(4)?)?;
            let closed = points.len() > 2 && points.first() == points.last();
            CadEntity::Polyline {
                layer,
                points,
                closed,
            }
        }
        "text_string_feature" => CadEntity::Text {
            layer,
            x: number(4)?,
            y: number(5)?,
            height: number(6)?,
            text: unquote(args.get(3)?),
        },
        _ => return None,
    })
}

fn place_sfc_geometry(
    entity: &CadEntity,
    args: &[String],
    override_layer: Option<&str>,
) -> Option<CadEntity> {
    let number = |i: usize| sfc_number(args.get(i)?);
    let (tx, ty, angle, sx, sy) = (number(2)?, number(3)?, number(4)?, number(5)?, number(6)?);
    let (sin, cos) = angle.to_radians().sin_cos();
    let point = |x: f64, y: f64| {
        (
            tx + cos * sx * x - sin * sy * y,
            ty + sin * sx * x + cos * sy * y,
        )
    };
    let layer_name = |layer: &String| {
        override_layer
            .map(str::to_string)
            .unwrap_or_else(|| layer.clone())
    };
    Some(match entity {
        CadEntity::Line {
            layer,
            x1,
            y1,
            x2,
            y2,
        } => {
            let (x1, y1) = point(*x1, *y1);
            let (x2, y2) = point(*x2, *y2);
            CadEntity::Line {
                layer: layer_name(layer),
                x1,
                y1,
                x2,
                y2,
            }
        }
        CadEntity::Circle { layer, cx, cy, r } if sx > 0.0 && sx == sy => {
            let (cx, cy) = point(*cx, *cy);
            CadEntity::Circle {
                layer: layer_name(layer),
                cx,
                cy,
                r: r * sx,
            }
        }
        CadEntity::Arc {
            layer,
            cx,
            cy,
            r,
            start_deg,
            end_deg,
        } if sx > 0.0 && sx == sy => {
            let (cx, cy) = point(*cx, *cy);
            CadEntity::Arc {
                layer: layer_name(layer),
                cx,
                cy,
                r: r * sx,
                start_deg: start_deg + angle,
                end_deg: end_deg + angle,
            }
        }
        CadEntity::Polyline {
            layer,
            points,
            closed,
        } => CadEntity::Polyline {
            layer: layer_name(layer),
            points: points.iter().map(|&(x, y)| point(x, y)).collect(),
            closed: *closed,
        },
        CadEntity::Text {
            layer,
            x,
            y,
            height,
            text,
        } => {
            let (x, y) = point(*x, *y);
            CadEntity::Text {
                layer: layer_name(layer),
                x,
                y,
                height: height * sy.abs(),
                text: text.clone(),
            }
        }
        _ => return None,
    })
}

fn parse_sxf_sfc(text: &str) -> CadDrawing {
    let mut drawing = CadDrawing {
        format: "SXF (SCADEC / .sfc)".into(),
        ..Default::default()
    };
    let layer_names: std::collections::BTreeMap<_, _> = text
        .lines()
        .filter_map(sfc_feature)
        .filter(|(kind, _, _)| *kind == "layer_feature")
        .filter_map(|(_, args, _)| Some((unquote(args.get(1)?), unquote(args.first()?))))
        .collect();
    let mut definitions = std::collections::BTreeMap::<String, Vec<CadEntity>>::new();
    // In numbered files each definition is written after its member geometry.
    // Store locations separately so definitions do not expand other definitions.
    let mut locations = Vec::new();
    for (kind, args, numbered) in text.lines().filter_map(sfc_feature) {
        match kind {
            "drawing_sheet_feature" => {
                if let Some(name) = args.first() {
                    drawing.title = unquote(name);
                }
                if numbered {
                    break;
                }
            }
            "sfig_org_feature" if numbered => {
                if let [name, kind, ..] = args.as_slice() {
                    let entities = std::mem::take(&mut drawing.entities);
                    let name = unquote(name);
                    let is_background = name.strip_prefix("$$ATRU$$")
                        .and_then(|attribute| attribute.split_once("$$"))
                        .is_some_and(|(_, attribute)| attribute.starts_with("背景色$$"));
                    // The background's marker geometry is private to the
                    // attribute. Geodetic subfigures require a different transform.
                    if !is_background && matches!(unquote(kind).as_str(), "1" | "3" | "4") {
                        definitions.insert(name, entities);
                    }
                    locations.clear();
                }
            }
            "sfig_locate_feature" if numbered => locations.push(args),
            _ => {
                if let Some(layer) = args.first() {
                    let layer = unquote(layer);
                    let layer = layer_names.get(&layer).cloned().unwrap_or(layer);
                    if let Some(entity) = sfc_geometry(kind, &args, layer) {
                        drawing.entities.push(entity);
                    }
                }
            }
        }
    }
    for args in locations {
        let Some(name) = args.get(1) else { continue };
        if let Some(entities) = definitions.get(&unquote(name)) {
            let layer = unquote(&args[0]);
            let override_layer =
                (layer != "0").then(|| layer_names.get(&layer).unwrap_or(&layer).as_str());
            drawing.entities.extend(
                entities
                    .iter()
                    .filter_map(|entity| place_sfc_geometry(entity, &args, override_layer)),
            );
        }
    }
    drawing
        .layers
        .extend(drawing.entities.iter().map(|entity| match entity {
            CadEntity::Line { layer, .. }
            | CadEntity::Circle { layer, .. }
            | CadEntity::Arc { layer, .. }
            | CadEntity::Polyline { layer, .. }
            | CadEntity::Text { layer, .. } => layer.clone(),
        }));
    drawing
}

fn split_sfc_args(rest: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in rest.chars() {
        match ch {
            '\'' => {
                in_quotes = !in_quotes;
                cur.push(ch);
            }
            ',' if !in_quotes => {
                out.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if let Some(inner) = s
        .strip_prefix("\\'")
        .and_then(|value| value.strip_suffix("\\'"))
    {
        return inner.replace("''", "'");
    }
    if let Some(inner) = s
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
    {
        return inner.replace("''", "'");
    }
    s.trim_matches('"').to_string()
}

fn parse_dxf(text: &str) -> CadDrawing {
    let mut drawing = CadDrawing {
        format: "DXF".into(),
        ..Default::default()
    };
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut i = 0usize;
    let mut in_entities = false;
    let mut kind: Option<String> = None;
    let mut layer = String::from("0");
    let mut x1 = 0.0f64;
    let mut y1 = 0.0f64;
    let mut x2 = 0.0f64;
    let mut y2 = 0.0f64;
    let mut r = 0.0f64;
    let mut start_deg = 0.0f64;
    let mut end_deg = 360.0f64;
    let mut text_val = String::new();
    let mut poly_pts: Vec<(f64, f64)> = Vec::new();
    let mut pending_x: Option<f64> = None;
    let mut closed = false;

    let flush = |drawing: &mut CadDrawing,
                 kind: &mut Option<String>,
                 layer: &mut String,
                 x1: &mut f64,
                 y1: &mut f64,
                 x2: &mut f64,
                 y2: &mut f64,
                 r: &mut f64,
                 start_deg: &mut f64,
                 end_deg: &mut f64,
                 text_val: &mut String,
                 poly_pts: &mut Vec<(f64, f64)>,
                 closed: &mut bool| {
        if let Some(k) = kind.take() {
            let l = layer.clone();
            drawing.layers.insert(l.clone());
            match k.as_str() {
                "LINE" => drawing.entities.push(CadEntity::Line {
                    layer: l,
                    x1: *x1,
                    y1: *y1,
                    x2: *x2,
                    y2: *y2,
                }),
                "CIRCLE" => drawing.entities.push(CadEntity::Circle {
                    layer: l,
                    cx: *x1,
                    cy: *y1,
                    r: *r,
                }),
                "ARC" => drawing.entities.push(CadEntity::Arc {
                    layer: l,
                    cx: *x1,
                    cy: *y1,
                    r: *r,
                    start_deg: *start_deg,
                    end_deg: *end_deg,
                }),
                "LWPOLYLINE" => drawing.entities.push(CadEntity::Polyline {
                    layer: l,
                    points: std::mem::take(poly_pts),
                    closed: *closed,
                }),
                "TEXT" | "MTEXT" => drawing.entities.push(CadEntity::Text {
                    layer: l,
                    x: *x1,
                    y: *y1,
                    height: if *r > 0.0 { *r } else { 2.5 },
                    text: std::mem::take(text_val),
                }),
                _ => {}
            }
        }
        *layer = "0".into();
        *x1 = 0.0;
        *y1 = 0.0;
        *x2 = 0.0;
        *y2 = 0.0;
        *r = 0.0;
        *start_deg = 0.0;
        *end_deg = 360.0;
        text_val.clear();
        poly_pts.clear();
        *closed = false;
    };

    while i + 1 < lines.len() {
        let code = lines[i].trim();
        let val = lines[i + 1].trim();
        i += 2;

        if code == "2" && val == "ENTITIES" {
            in_entities = true;
            continue;
        }
        if !in_entities {
            continue;
        }
        if code == "0" {
            flush(
                &mut drawing,
                &mut kind,
                &mut layer,
                &mut x1,
                &mut y1,
                &mut x2,
                &mut y2,
                &mut r,
                &mut start_deg,
                &mut end_deg,
                &mut text_val,
                &mut poly_pts,
                &mut closed,
            );
            pending_x = None;
            if val == "ENDSEC" || val == "EOF" {
                break;
            }
            kind = Some(val.to_string());
            continue;
        }
        let is_lwpoly = kind.as_deref() == Some("LWPOLYLINE");
        match code {
            "8" => layer = val.to_string(),
            "10" => {
                if let Ok(v) = val.parse::<f64>() {
                    if is_lwpoly {
                        pending_x = Some(v);
                    } else {
                        x1 = v;
                    }
                }
            }
            "20" => {
                if let Ok(v) = val.parse::<f64>() {
                    if is_lwpoly {
                        if let Some(px) = pending_x.take() {
                            poly_pts.push((px, v));
                        }
                    } else {
                        y1 = v;
                    }
                }
            }
            "11" => if let Ok(v) = val.parse() { x2 = v },
            "21" => if let Ok(v) = val.parse() { y2 = v },
            "40" => if let Ok(v) = val.parse() { r = v },
            "50" => if let Ok(v) = val.parse() { start_deg = v },
            "51" => if let Ok(v) = val.parse() { end_deg = v },
            "70" => if let Ok(v) = val.parse::<i32>() { closed = (v & 1) != 0 },
            "1" => text_val = val.to_string(),
            _ => {}
        }
    }
    flush(
        &mut drawing,
        &mut kind,
        &mut layer,
        &mut x1,
        &mut y1,
        &mut x2,
        &mut y2,
        &mut r,
        &mut start_deg,
        &mut end_deg,
        &mut text_val,
        &mut poly_pts,
        &mut closed,
    );
    drawing
}

pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let drawing = parse(data)?;
    if drawing.entities.is_empty() {
        return Err(Error::new(format!(
            "{}: no 2D vector entities to render to SVG",
            drawing.format
        )));
    }
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut expand = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    };
    for e in &drawing.entities {
        match e {
            CadEntity::Line { x1, y1, x2, y2, .. } => {
                expand(*x1, *y1);
                expand(*x2, *y2);
            }
            CadEntity::Circle { cx, cy, r, .. } | CadEntity::Arc { cx, cy, r, .. } => {
                expand(cx - r, cy - r);
                expand(cx + r, cy + r);
            }
            CadEntity::Polyline { points, .. } => {
                for &(x, y) in points {
                    expand(x, y);
                }
            }
            CadEntity::Text { x, y, height, .. } => {
                expand(*x, *y);
                expand(x + height, y + height);
            }
        }
    }
    let span_x = (max_x - min_x).max(1.0);
    let span_y = (max_y - min_y).max(1.0);
    let pad = span_x.max(span_y) * 0.04;
    let vb_x = min_x - pad;
    let vb_y = -(max_y + pad);
    let vb_w = span_x + 2.0 * pad;
    let vb_h = span_y + 2.0 * pad;
    let stroke_w = (vb_w.max(vb_h) / 600.0).max(0.05);

    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{vb_x:.3} {vb_y:.3} {vb_w:.3} {vb_h:.3}\">\n\
         <rect x=\"{vb_x:.3}\" y=\"{vb_y:.3}\" width=\"{vb_w:.3}\" height=\"{vb_h:.3}\" fill=\"#ffffff\"/>\n\
         <g fill=\"none\" stroke=\"#111827\" stroke-width=\"{stroke_w:.4}\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\n"
    );
    for e in &drawing.entities {
        match e {
            CadEntity::Line { x1, y1, x2, y2, .. } => {
                svg.push_str(&format!(
                    "  <line x1=\"{x1:.3}\" y1=\"{:.3}\" x2=\"{x2:.3}\" y2=\"{:.3}\"/>\n",
                    -y1, -y2
                ));
            }
            CadEntity::Circle { cx, cy, r, .. } => {
                svg.push_str(&format!(
                    "  <circle cx=\"{cx:.3}\" cy=\"{:.3}\" r=\"{r:.3}\"/>\n",
                    -cy
                ));
            }
            CadEntity::Arc {
                cx,
                cy,
                r,
                start_deg,
                end_deg,
                ..
            } => {
                let s = start_deg.to_radians();
                let e_rad = end_deg.to_radians();
                let sx = cx + r * s.cos();
                let sy = -(cy + r * s.sin());
                let ex = cx + r * e_rad.cos();
                let ey = -(cy + r * e_rad.sin());
                let mut sweep = end_deg - start_deg;
                if sweep <= 0.0 {
                    sweep += 360.0;
                }
                let large = if sweep > 180.0 { 1 } else { 0 };
                svg.push_str(&format!(
                    "  <path d=\"M {sx:.3} {sy:.3} A {r:.3} {r:.3} 0 {large} 0 {ex:.3} {ey:.3}\"/>\n"
                ));
            }
            CadEntity::Polyline { points, closed, .. } => {
                if !points.is_empty() {
                    let pts: String = points
                        .iter()
                        .map(|(x, y)| format!("{x:.3},{:.3}", -y))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let tag = if *closed { "polygon" } else { "polyline" };
                    svg.push_str(&format!("  <{tag} points=\"{pts}\"/>\n"));
                }
            }
            CadEntity::Text { x, y, height, text, .. } => {
                let escaped = text
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                svg.push_str(&format!(
                    "  <text x=\"{x:.3}\" y=\"{:.3}\" font-size=\"{height:.3}\" fill=\"#111827\" stroke=\"none\" font-family=\"sans-serif\">{escaped}</text>\n",
                    -y
                ));
            }
        }
    }
    svg.push_str("</g>\n</svg>\n");
    Ok(svg)
}

pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let drawing = parse(data)?;
    let title = if drawing.title.is_empty() {
        drawing.format.clone()
    } else {
        format!("{} — {}", drawing.title, drawing.format)
    };
    let mut md = format!("# {title}\n\n");
    md.push_str(&format!("- **Format:** {}\n", drawing.format));
    md.push_str(&format!("- **Entities:** {}\n", drawing.entities.len()));
    md.push_str(&format!("- **Layers:** {}\n", drawing.layers.len()));
    if drawing.skipped_items > 0 {
        md.push_str(&format!("- **Items omitted from preview:** {}\n", drawing.skipped_items));
    }
    if !drawing.layers.is_empty() {
        let list: Vec<_> = drawing.layers.iter().cloned().collect();
        md.push_str(&format!("- **Layer names:** {}\n", list.join(", ")));
    }
    let texts: Vec<_> = drawing
        .entities
        .iter()
        .filter_map(|e| match e {
            CadEntity::Text { layer, text, .. } if !text.trim().is_empty() => {
                Some((layer.as_str(), text.trim()))
            }
            _ => None,
        })
        .collect();
    if !texts.is_empty() {
        md.push_str("\n## Extracted Text\n\n| Layer | Text |\n| --- | --- |\n");
        for (layer, t) in texts {
            md.push_str(&format!(
                "| `{}` | {} |\n",
                layer.replace('|', "\\|"),
                t.replace('|', "\\|").replace(['\r', '\n'], " ")
            ));
        }
    }
    if !drawing.attachments.is_empty() {
        md.push_str("\n## Attachments (SAF / Images)\n\n| File | Kind | Size | Details |\n| --- | --- | --- | --- |\n");
        for att in &drawing.attachments {
            let details = if let Some((w, h)) = att.dimensions {
                format!("{w}x{h} px")
            } else if !att.summary_lines.is_empty() {
                att.summary_lines
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; ")
            } else {
                "-".to_string()
            };
            md.push_str(&format!(
                "| `{}` | {} | {} B | {} |\n",
                att.name.replace('|', "\\|"),
                att.kind,
                att.bytes,
                details.replace('|', "\\|")
            ));
        }
    }
    if !drawing.unresolved_attachments.is_empty() {
        md.push_str("\n## Unresolved Attachments\n\n");
        for missing in &drawing.unresolved_attachments {
            md.push_str(&format!("- `{}`\n", missing));
        }
    }
    if !drawing.unsupported_elements.is_empty() {
        md.push_str("\n## Unsupported Elements\n\n");
        for elem in &drawing.unsupported_elements {
            md.push_str(&format!("- `{}`\n", elem));
        }
    }
    Ok(md)
}

pub fn open(data: &[u8]) -> Result<Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dxf_and_renders_svg() {
        let dxf = concat!(
            "0\nSECTION\n2\nENTITIES\n",
            "0\nLINE\n8\nWALL\n10\n0\n20\n0\n11\n100\n21\n0\n",
            "0\nCIRCLE\n8\nAXIS\n10\n50\n20\n50\n40\n20\n",
            "0\nTEXT\n8\nNOTE\n10\n10\n20\n10\n40\n5\n1\n平面図\n",
            "0\nENDSEC\n0\nEOF\n",
        );
        assert!(is_dxf(dxf.as_bytes()));
        let svg = to_svg(dxf.as_bytes()).unwrap();
        assert!(svg.contains("<line"));
        assert!(svg.contains("<circle"));
        assert!(svg.contains("平面図"));
        let md = to_markdown(dxf.as_bytes()).unwrap();
        assert!(md.contains("WALL"));
    }

    #[test]
    fn parses_sxf_sfc_and_detects_jww() {
        let sfc = concat!(
            "SXF\n",
            "drawing_sheet_feature('一般図', 1, 0, 594.0, 420.0);\n",
            "line_feature('外形線', 1, 1, 1, 0.0, 0.0, 100.0, 50.0);\n",
            "text_string_feature('注記', 1, 1, '橋梁平面図', 10.0, 20.0, 5.0, 3.0, 0.0, 0.0, 1);\n",
        );
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode(sfc);
        assert!(is_sxf_sfc(&sjis));
        let svg = to_svg(&sjis).unwrap();
        assert!(svg.contains("<line"));
        assert!(svg.contains("橋梁平面図"));

        let mut jww = b"JwwData.".to_vec();
        jww.extend_from_slice(&700u32.to_le_bytes());
        assert!(is_jww(&jww));
        let md = to_markdown(&jww).unwrap();
        assert!(md.contains("version 700"));
    }

    #[test]
    fn reads_numbered_sfc_features_with_layers_and_placed_geometry() {
        let sfc = r#"ISO-10303-21;
HEADER; FILE_DESCRIPTION(('SCADEC level2 feature_mode'),'2;1'); ENDSEC;
DATA;
/*SXF
#1 = polyline_feature('0','1','1','1','2','(-20,-10)','(-20,-10)')
SXF*/
/*SXF
#2 = sfig_org_feature('$$ATRU$$1$$背景色$$色$$0_0_0','3')
SXF*/
/*SXF
#10 = polyline_feature('4','1','1','1','2','(10,20)','(0,0)')
SXF*/
/*SXF
#20 = sfig_org_feature(\'Part A\','1')
SXF*/
/*SXF
#30 = sfig_locate_feature('0',\'Part A\','100','200','0','2','2')
SXF*/
/*SXF
#40 = text_string_feature('4','1','1',\'設備, A\','12','15','3')
SXF*/
/*SXF
#45 = sfig_locate_feature('0','$$ATRU$$1$$背景色$$色$$0_0_0','0','0','0','1','1')
SXF*/
/*SXF
#50 = drawing_sheet_feature(\'配置図\','1','1','841','594')
SXF*/
/*SXF
#60 = layer_feature(\'構造線\','4')
SXF*/
ENDSEC; END-ISO-10303-21;"#;
        let (sfc, _, _) = encoding_rs::SHIFT_JIS.encode(sfc);
        assert!(is_sxf_sfc(&sfc));
        assert!(!is_sxf_p21(&sfc));
        let drawing = parse(&sfc).unwrap();
        assert_eq!(drawing.title, "配置図");
        assert_eq!(
            drawing
                .layers
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["構造線"]
        );
        assert_eq!(drawing.entities.len(), 2);
        assert!(drawing.entities.contains(&CadEntity::Polyline {
            layer: "構造線".into(),
            points: vec![(120.0, 200.0), (140.0, 200.0)],
            closed: false,
        }));
        assert!(to_svg(&sfc).unwrap().contains("設備, A"));
    }

    #[test]
    fn distinguishes_sxf_step_ap202_from_sfc() {
        let p21 = b"ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('SCADEC level2 AP202_mode'),'2;1');\nFILE_NAME('sample.P21');\nENDSEC;\nDATA;\n#10=POLYLINE('$$SXF',(#1,#2));\nENDSEC;";
        assert!(is_sxf_p21(p21));
        assert!(!is_sxf_sfc(p21));
        let drawing = parse(p21).unwrap();
        assert!(drawing.format.contains(".p21"));
        assert!(drawing.entities.is_empty());
    }

    #[test]
    fn parses_synthetic_jww_entities_to_svg_and_markdown() {
        let mut jww = b"JwwData.".to_vec();
        jww.extend_from_slice(&700u32.to_le_bytes());
        let (memo_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("建築平面図");
        jww.push(memo_sjis.len() as u8);
        jww.extend_from_slice(&memo_sjis);
        // Zero-filled variable header (all CStrings empty = 1 byte 0x00)
        let header_tail = 8
            + 16 * (20 + 16 * 8)
            + (14 * 4 + 100)
            + 16 * 16
            + 16
            + 96
            + (8 * 28 + 44 + 12)
            + (10 * 8 + 8 + 10 * 8 + 10 * 16 + 8 * 16 + 5 * 20 + 4 * 16 + 144)
            + 257 * 8
            + 257 * 17
            + 33 * 16
            + 33 * (1 + 4 + 10 * 8)
            + (10 * 28 + 100);
        jww.extend(std::iter::repeat_n(0u8, header_tail));

        // 2 entities: CDataSen + CDataMoji
        jww.extend_from_slice(&2u16.to_le_bytes());

        // Entity 1: new class CDataSen
        jww.extend_from_slice(&0xFFFFu16.to_le_bytes());
        jww.extend_from_slice(&700u16.to_le_bytes());
        jww.extend_from_slice(&8u16.to_le_bytes());
        jww.extend_from_slice(b"CDataSen");
        jww.extend(std::iter::repeat_n(0u8, 15));
        for v in [0.0f64, 0.0, 100.0, 50.0] {
            jww.extend_from_slice(&v.to_le_bytes());
        }

        // Entity 2: new class CDataMoji
        jww.extend_from_slice(&0xFFFFu16.to_le_bytes());
        jww.extend_from_slice(&700u16.to_le_bytes());
        jww.extend_from_slice(&9u16.to_le_bytes());
        jww.extend_from_slice(b"CDataMoji");
        let mut moji = vec![0u8; 83];
        moji[15..23].copy_from_slice(&10.0f64.to_le_bytes());
        moji[23..31].copy_from_slice(&20.0f64.to_le_bytes());
        moji[59..67].copy_from_slice(&3.5f64.to_le_bytes());
        jww.extend_from_slice(&moji);
        jww.push(0); // font name empty
        let (txt_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("耐震天井");
        jww.push(txt_sjis.len() as u8);
        jww.extend_from_slice(&txt_sjis);

        let drawing = parse(&jww).unwrap();
        assert_eq!(drawing.title, "建築平面図");
        assert_eq!(drawing.entities.len(), 2);

        let svg = to_svg(&jww).unwrap();
        assert!(svg.contains("<line"));
        assert!(svg.contains("耐震天井"));
        let md = to_markdown(&jww).unwrap();
        assert!(md.contains("建築平面図"));
        assert!(md.contains("耐震天井"));
    }

    #[test]
    fn parses_jww_point_and_dimension_entities() {
        let mut jww = b"JwwData.".to_vec();
        jww.extend_from_slice(&700u32.to_le_bytes());
        jww.push(0); // empty memo
        let header_tail = 8
            + 16 * (20 + 16 * 8)
            + (14 * 4 + 100)
            + 16 * 16
            + 16
            + 96
            + (8 * 28 + 44 + 12)
            + (10 * 8 + 8 + 10 * 8 + 10 * 16 + 8 * 16 + 5 * 20 + 4 * 16 + 144)
            + 257 * 8
            + 257 * 17
            + 33 * 16
            + 33 * (1 + 4 + 10 * 8)
            + (10 * 28 + 100);
        jww.extend(std::iter::repeat_n(0u8, header_tail));
        jww.extend_from_slice(&2u16.to_le_bytes()); // 2 entities

        // 1) CDataTen (point)
        jww.extend_from_slice(&0xFFFFu16.to_le_bytes());
        jww.extend_from_slice(&700u16.to_le_bytes());
        jww.extend_from_slice(&8u16.to_le_bytes());
        jww.extend_from_slice(b"CDataTen");
        jww.extend(std::iter::repeat_n(0u8, 15));
        jww.extend_from_slice(&12.5f64.to_le_bytes()); // cx
        jww.extend_from_slice(&24.5f64.to_le_bytes()); // cy
        jww.extend(std::iter::repeat_n(0u8, 4)); // remaining bytes to 35

        // 2) CDataSunpou (dimension line + Shift-JIS text)
        jww.extend_from_slice(&0xFFFFu16.to_le_bytes());
        jww.extend_from_slice(&700u16.to_le_bytes());
        jww.extend_from_slice(&11u16.to_le_bytes());
        jww.extend_from_slice(b"CDataSunpou");
        jww.extend(std::iter::repeat_n(0u8, 15));
        for v in [0.0f64, 50.0, 100.0, 50.0] {
            jww.extend_from_slice(&v.to_le_bytes());
        }
        jww.extend(std::iter::repeat_n(0u8, 145 - 47));
        jww.push(0); // font name
        let (dim_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("1000mm");
        jww.push(dim_sjis.len() as u8);
        jww.extend_from_slice(&dim_sjis);
        jww.extend(std::iter::repeat_n(0u8, 236));

        let drawing = parse(&jww).unwrap();
        assert_eq!(drawing.entities.len(), 3); // Circle + Line + Text
        let svg = to_svg(&jww).unwrap();
        assert!(svg.contains("<circle"));
        assert!(svg.contains("<line"));
        assert!(svg.contains("1000mm"));
    }

    #[test]
    fn parses_sxf_p2z_and_sfz_archives_with_saf_and_images() {
        let mut png_bytes = Vec::new();
        let img = image::RgbaImage::from_pixel(2, 3, image::Rgba([255, 0, 0, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();

        let sfc_text = concat!(
            "SCADEC\n",
            "/*SXF\n",
            "drawing_sheet_feature('平面図',1,0,841,594)\n",
            "layer_feature('1','WALL')\n",
            "line_feature('1',1,0,0,100,50,1,1)\n",
            "text_string_feature('1',1,10,10,5,0,0,'./attr/info.saf',0,1,1)\n",
            "text_string_feature('1',1,20,20,5,0,0,'missing.tif',0,1,1)\n",
            "SXF*/\n",
        );
        let saf_text = "DRAWING_NO=A-001\nIMAGE=./img/ref.png\n";

        let mut writer = ibis_ooxml::zip::Writer::new();
        let meta = ibis_ooxml::zip::EntryMeta::default();
        writer.add("drawings/plan.sfc", meta.clone(), sfc_text.as_bytes()).unwrap();
        writer.add("drawings/attr/info.saf", meta.clone(), saf_text.as_bytes()).unwrap();
        writer.add("drawings/attr/img/ref.png", meta.clone(), &png_bytes).unwrap();
        let sfz = writer.finish().unwrap();

        assert!(is_sxf_archive(&sfz));
        assert!(is_cad(&sfz));

        let drawing = parse(&sfz).unwrap();
        assert_eq!(drawing.format, "SXF (.sfz / .sfc)");
        assert_eq!(drawing.title, "平面図");
        assert!(!drawing.entities.is_empty());
        assert_eq!(drawing.attachments.len(), 2);
        assert!(drawing.attachments.iter().any(|a| a.kind == "SAF" && a.name == "drawings/attr/info.saf"));
        assert!(drawing.attachments.iter().any(|a| a.kind == "Image" && a.dimensions == Some((2, 3))));
        assert_eq!(drawing.unresolved_attachments, vec!["missing.tif".to_string()]);

        let svg = to_svg(&sfz).unwrap();
        assert!(svg.contains("<line"));
        let md = to_markdown(&sfz).unwrap();
        assert!(md.contains("## Attachments (SAF / Images)"));
        assert!(md.contains("2x3 px"));
        assert!(md.contains("## Unresolved Attachments"));
        assert!(md.contains("missing.tif"));

        let mut multi_writer = ibis_ooxml::zip::Writer::new();
        multi_writer.add("a.p21", meta.clone(), b"ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n").unwrap();
        multi_writer.add("b.sfc", meta, sfc_text.as_bytes()).unwrap();
        let multi_zip = multi_writer.finish().unwrap();
        assert!(parse(&multi_zip).is_err());
    }

    fn sfz_with(sfc: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ibis_ooxml::zip::Writer::new();
        let meta = ibis_ooxml::zip::EntryMeta::default();
        writer.add("drawings/plan.sfc", meta.clone(), sfc.as_bytes()).unwrap();
        for (name, bytes) in extra {
            writer.add(name, meta.clone(), bytes).unwrap();
        }
        writer.finish().unwrap()
    }

    #[test]
    fn sxf_archive_with_many_references_stays_bounded() {
        // 200k distinct picture names: the old linear de-duplication took minutes here.
        let mut refs = String::new();
        for i in 0..200_000 {
            refs.push_str(&format!("r{i}.png,"));
        }
        let sfc = format!(
            "SCADEC\n/*SXF\ndrawing_sheet_feature('A',1,0,841,594)\nline_feature('1',1,0,0,100,50,1,1)\ncomment('{refs}')\nSXF*/\n"
        );
        let sfz = sfz_with(&sfc, &[("drawings/r1.png", b"not an image")]);
        let started = std::time::Instant::now();
        let drawing = parse(&sfz).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
        assert_eq!(drawing.attachments.len(), 1);
        assert_eq!(drawing.unresolved_attachments.len(), MAX_SXF_REFERENCES - 1);
        assert!(drawing.unresolved_attachments.contains(&"r0.png".to_string()));
    }

    #[test]
    fn sxf_archive_refuses_an_entry_that_expands_past_the_limit() {
        let sfc = "SCADEC\n/*SXF\ndrawing_sheet_feature('A',1,0,841,594)\nSXF*/\n";
        let mut sfz = sfz_with(sfc, &[]);
        // Declare a 1 GiB expanded size in the central directory (a deflate bomb would carry this honestly).
        let cd = sfz.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        sfz[cd + 24..cd + 28].copy_from_slice(&(1u32 << 30).to_le_bytes());
        let err = parse(&sfz).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("上限") || msg.contains("超える"), "{msg}");
    }

    #[test]
    fn sxf_archive_reads_attachment_size_from_the_image_header() {
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(5, 7, image::Rgba([0, 0, 0, 255])))
            .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
        let sfc = "SCADEC\n/*SXF\ndrawing_sheet_feature('A',1,0,841,594)\ncomment('./PIC.PNG')\nSXF*/\n";
        let drawing = parse(&sfz_with(sfc, &[("drawings/pic.png", &png_bytes)])).unwrap();
        assert_eq!(drawing.attachments.len(), 1);
        assert_eq!(drawing.attachments[0].dimensions, Some((5, 7)));
    }
}
