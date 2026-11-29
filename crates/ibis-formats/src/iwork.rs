//! Apple iWork (`.pages`, `.numbers`, `.key`) inspector and QuickLook PDF / metadata opener.

use std::collections::HashSet;

use crate::{Error, Opened, zip::Archive};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IworkSummary {
    pub app_kind: &'static str,
    pub has_preview_pdf: bool,
    pub entry_count: usize,
    pub extracted_texts: Vec<String>,
}

/// Returns true when `data` is an Apple iWork ZIP package (`.pages`, `.numbers`, `.key`).
pub fn is_iwork(data: &[u8]) -> bool {
    if !data.starts_with(b"PK\x03\x04") {
        return false;
    }
    let Ok(archive) = Archive::new(data) else {
        return false;
    };
    let names = archive.names();
    let has_index_iwa = names
        .iter()
        .any(|n| n.starts_with("Index/") && n.ends_with(".iwa"));
    let has_quicklook_meta = names.iter().any(|n| n == "QuickLook/Preview.pdf")
        && names
            .iter()
            .any(|n| n == "Metadata/Properties.plist" || n == "index.apxl" || n == "index.xml");
    has_index_iwa || has_quicklook_meta
}

fn extract_ascii_and_utf8_runs(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = Vec::new();
    for &b in bytes {
        if (0x20..=0x7E).contains(&b) {
            cur.push(b);
        } else {
            if cur.len() >= 4 {
                if let Ok(s) = std::str::from_utf8(&cur) {
                    let t = s.trim();
                    if t.len() >= 4 && !t.starts_with("TSP.") && seen.insert(t.to_string()) {
                        out.push(t.to_string());
                    }
                }
            }
            cur.clear();
        }
    }
    if cur.len() >= 4 {
        if let Ok(s) = std::str::from_utf8(&cur) {
            let t = s.trim();
            if t.len() >= 4 && !t.starts_with("TSP.") && seen.insert(t.to_string()) {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// Inspects an Apple iWork package.
pub fn inspect_iwork(data: &[u8]) -> Result<IworkSummary, Error> {
    if !is_iwork(data) {
        return Err(Error::new("Not an Apple iWork (.pages/.numbers/.key) package"));
    }
    let archive = Archive::new(data)?;
    let names = archive.names();
    let has_preview_pdf = names.iter().any(|n| n == "QuickLook/Preview.pdf");
    let app_kind = if names.iter().any(|n| n.contains("CalculationEngine")) {
        "Apple Numbers (.numbers)"
    } else if names.iter().any(|n| n.contains("Slide")) {
        "Apple Keynote (.key)"
    } else {
        "Apple Pages (.pages)"
    };

    let mut extracted_texts = Vec::new();
    if let Ok(Some(props)) = archive.read("Metadata/Properties.plist") {
        extracted_texts.extend(extract_ascii_and_utf8_runs(&props));
    }
    for name in &names {
        if extracted_texts.len() >= 80 {
            break;
        }
        if name.ends_with(".iwa") {
            if let Ok(Some(bytes)) = archive.read(name) {
                for t in extract_ascii_and_utf8_runs(&bytes) {
                    if extracted_texts.len() >= 80 {
                        break;
                    }
                    if !extracted_texts.contains(&t) {
                        extracted_texts.push(t);
                    }
                }
            }
        }
    }

    Ok(IworkSummary {
        app_kind,
        has_preview_pdf,
        entry_count: names.len(),
        extracted_texts,
    })
}

/// Opens an Apple iWork package: prefers `QuickLook/Preview.pdf` as `Kind::Pdf`, falling back to Markdown.
pub fn open_iwork(data: &[u8]) -> Result<Opened, Error> {
    let archive = Archive::new(data)?;
    if let Ok(Some(pdf_bytes)) = archive.read("QuickLook/Preview.pdf") {
        if pdf_bytes.starts_with(b"%PDF-") {
            return crate::save::open(pdf_bytes);
        }
    }
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

/// Renders an Apple iWork package summary as Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_iwork(data)?;
    let mut out = format!("# {}\n\n", s.app_kind);
    out.push_str("## パッケージ概要\n\n");
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    out.push_str(&format!("| アプリケーション | {} |\n", s.app_kind));
    out.push_str(&format!("| 収録ファイル数 | {} |\n", s.entry_count));
    out.push_str(&format!(
        "| QuickLook Preview.pdf | {} |\n\n",
        if s.has_preview_pdf { "あり" } else { "なし" }
    ));

    if !s.extracted_texts.is_empty() {
        out.push_str("## 抽出メタデータ・テキスト\n\n");
        for t in &s.extracted_texts {
            out.push_str(&format!("- {t}\n"));
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for &(name, content) in files {
            let offset = out.len() as u32;
            let nb = name.as_bytes();
            let sz = content.len() as u32;
            out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&[0u8; 12]);
            out.extend_from_slice(&sz.to_le_bytes());
            out.extend_from_slice(&sz.to_le_bytes());
            out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(nb);
            out.extend_from_slice(content);

            central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&[0u8; 12]);
            central.extend_from_slice(&sz.to_le_bytes());
            central.extend_from_slice(&sz.to_le_bytes());
            central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0u8; 12]);
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(nb);
        }
        let cd_off = out.len() as u32;
        let cd_sz = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_sz.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn detects_and_inspects_iwork_package() {
        let zip = build_stored_zip(&[
            ("Index/Document.iwa", b"\x00\x01Hello iWork Pages Document\x00"),
            ("Metadata/Properties.plist", b"Pages 14.0"),
        ]);
        assert!(is_iwork(&zip));
        let summary = inspect_iwork(&zip).expect("inspect_iwork");
        assert_eq!(summary.app_kind, "Apple Pages (.pages)");
        let md = to_markdown(&zip).expect("to_markdown");
        assert!(md.contains("Hello iWork Pages Document"));
    }
}
