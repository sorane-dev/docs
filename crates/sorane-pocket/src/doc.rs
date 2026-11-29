// SPDX-License-Identifier: AGPL-3.0-only
//! Document loading, section pagination, line wrapping, and search for sorane-pocket.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use unicode_width::UnicodeWidthChar;

/// Default maximum document file size (16 MiB) to stay safe within 512 MiB RAM on Cardputer Zero.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Visible text columns per line on a 320x170 display (~11px font, 304px text width).
pub const DEFAULT_WRAP_COLS: usize = 44;

/// Maximum lines per generated section when splitting long prose documents.
const MAX_LINES_PER_SECTION: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocFormat {
    Markdown,
    Text,
    Word,
    Excel,
    PowerPoint,
    Pdf,
    Ichitaro,
    Odf,
    Epub,
    Legacy,
}

impl DocFormat {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Markdown => "MD",
            Self::Text => "TXT",
            Self::Word => "DOC",
            Self::Excel => "XLS",
            Self::PowerPoint => "PPT",
            Self::Pdf => "PDF",
            Self::Ichitaro => "JTD",
            Self::Odf => "ODF",
            Self::Epub => "EPB",
            Self::Legacy => "LEG",
        }
    }

    pub fn is_directly_editable(self) -> bool {
        matches!(self, Self::Markdown | Self::Text)
    }

    pub fn from_extension(ext: Option<&str>) -> Option<Self> {
        let ext = ext?.to_ascii_lowercase();
        match ext.as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "txt" | "log" | "json" | "toml" | "yaml" | "yml" => Some(Self::Text),
            "docx" | "docm" | "dotx" | "dotm" | "doc" | "dot" => Some(Self::Word),
            "xlsx" | "xlsm" | "xlsb" | "xls" | "csv" | "tsv" | "tab" => Some(Self::Excel),
            "pptx" | "pptm" | "ppsx" | "ppsm" | "ppt" => Some(Self::PowerPoint),
            "pdf" => Some(Self::Pdf),
            "jtd" | "jtt" | "jttc" => Some(Self::Ichitaro),
            "odt" | "ott" | "ods" | "ots" | "odp" | "otp" => Some(Self::Odf),
            "epub" => Some(Self::Epub),
            "hwp" | "hwpx" | "wpd" | "wp6" | "uot" => Some(Self::Legacy),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DocSection {
    pub title: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct LoadedDocument {
    pub path: PathBuf,
    pub file_name: String,
    pub format: DocFormat,
    pub raw_text: String,
    pub sections: Vec<DocSection>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchHit {
    pub section: usize,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct DirEntryItem {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub badge: String,
}

pub fn max_file_bytes() -> u64 {
    std::env::var("SORANE_POCKET_MAX_MB")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(|mb| mb.saturating_mul(1024 * 1024))
        .filter(|&b| b > 0)
        .unwrap_or(DEFAULT_MAX_FILE_BYTES)
}

pub fn list_directory(dir: &Path) -> Result<Vec<DirEntryItem>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("Failed to read directory: {e}"))?;
    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let is_dir = path.is_dir();
        if is_dir {
            dirs.push(DirEntryItem {
                path,
                name,
                is_dir: true,
                badge: "DIR".to_string(),
            });
        } else {
            let ext = path.extension().and_then(|e| e.to_str());
            if let Some(fmt) = DocFormat::from_extension(ext) {
                files.push(DirEntryItem {
                    path,
                    name,
                    is_dir: false,
                    badge: fmt.badge().to_string(),
                });
            }
        }
    }

    dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    dirs.extend(files);
    Ok(dirs)
}

pub fn load_document(path: &Path, wrap_cols: usize) -> Result<LoadedDocument, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Cannot stat file: {e}"))?;
    if !meta.is_file() {
        return Err("Not a regular file".to_string());
    }
    let limit = max_file_bytes();
    if meta.len() > limit {
        return Err(format!(
            "File too large ({:.1} MiB > {:.1} MiB limit)",
            meta.len() as f64 / (1024.0 * 1024.0),
            limit as f64 / (1024.0 * 1024.0)
        ));
    }

    let data = std::fs::read(path).map_err(|e| format!("Cannot read file: {e}"))?;
    let ext = path.extension().and_then(|e| e.to_str());
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "untitled".to_string());

    let (format, raw_text, sections) = load_from_bytes(ext, &data, wrap_cols)?;
    Ok(LoadedDocument {
        path: path.to_path_buf(),
        file_name,
        format,
        raw_text,
        sections,
    })
}

pub fn load_from_bytes(
    ext: Option<&str>,
    data: &[u8],
    wrap_cols: usize,
) -> Result<(DocFormat, String, Vec<DocSection>), String> {
    let is_pdf = ext.is_some_and(|e| e.eq_ignore_ascii_case("pdf")) || data.starts_with(b"%PDF-");
    if is_pdf {
        let mut container = ibis_pdf::PdfContainer::from_bytes(Arc::<[u8]>::from(data.to_vec()))
            .map_err(|e| format!("PDF error: {e}"))?;
        let mut sections = Vec::new();
        let mut full = String::new();
        let mut page_idx = 0usize;
        ibis_pdf::interpret::visit_text_scenes(&mut container, |scene| {
            page_idx += 1;
            let text = scene.text_index.plain_text().trim_end().to_string();
            if !full.is_empty() {
                full.push_str("\n\n---\n\n");
            }
            full.push_str(&text);
            let lines = wrap_text(&text, wrap_cols);
            sections.push(DocSection {
                title: format!("Page {page_idx}"),
                lines,
            });
            Ok(())
        })
        .map_err(|e| format!("PDF extract error: {e}"))?;

        if sections.is_empty() {
            sections.push(DocSection {
                title: "Page 1".to_string(),
                lines: vec!["(No extractable text)".to_string()],
            });
        }
        return Ok((DocFormat::Pdf, full, sections));
    }

    let fmt = DocFormat::from_extension(ext).unwrap_or(DocFormat::Text);

    if fmt == DocFormat::Text {
        let text = String::from_utf8_lossy(data).into_owned();
        let sections = paginate_markdown(&text, wrap_cols, "Text");
        return Ok((DocFormat::Text, text, sections));
    }

    let md = match fmt {
        DocFormat::Odf => {
            let pres = ibis_odf::read(data).map_err(|e| format!("ODF error: {e}"))?;
            ibis_formats::markdown::export_presentation_to_markdown(&pres)
                .map_err(|e| format!("ODF export error: {e}"))?
        }
        DocFormat::Ichitaro => {
            let pres = ibis_jtd::read(data).map_err(|e| format!("JTD error: {e}"))?;
            ibis_formats::markdown::export_presentation_to_markdown(&pres)
                .map_err(|e| format!("JTD export error: {e}"))?
        }
        _ => {
            let extracted = ibis_formats::extract::extract_to_markdown(ext, data)
                .map_err(|e| format!("Extract error: {e}"))?;
            extracted.markdown
        }
    };

    let prefix = match fmt {
        DocFormat::PowerPoint => "Slide",
        DocFormat::Excel => "Sheet",
        _ => "Sec",
    };
    let sections = paginate_markdown(&md, wrap_cols, prefix);
    Ok((fmt, md, sections))
}

pub fn paginate_markdown(text: &str, wrap_cols: usize, prefix: &str) -> Vec<DocSection> {
    let mut raw_chunks: Vec<(String, String)> = Vec::new();
    let mut current_title: Option<String> = None;
    let mut current_buf = String::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "---" && !current_buf.trim().is_empty() {
            let title = current_title
                .take()
                .unwrap_or_else(|| format!("{prefix} {}", raw_chunks.len() + 1));
            raw_chunks.push((title, std::mem::take(&mut current_buf)));
            continue;
        }
        if (trimmed.starts_with("# ") || trimmed.starts_with("## "))
            && !current_buf.trim().is_empty()
            && current_buf.lines().count() >= 12
        {
            let title = current_title
                .take()
                .unwrap_or_else(|| format!("{prefix} {}", raw_chunks.len() + 1));
            raw_chunks.push((title, std::mem::take(&mut current_buf)));
            current_title = Some(trimmed.trim_start_matches('#').trim().to_string());
        } else if current_title.is_none() && trimmed.starts_with('#') {
            current_title = Some(trimmed.trim_start_matches('#').trim().to_string());
        }
        current_buf.push_str(line);
        current_buf.push('\n');
    }

    if !current_buf.trim().is_empty() || raw_chunks.is_empty() {
        let title = current_title
            .take()
            .unwrap_or_else(|| format!("{prefix} {}", raw_chunks.len() + 1));
        raw_chunks.push((title, current_buf));
    }

    let mut sections = Vec::new();
    for (title, chunk) in raw_chunks {
        let wrapped = wrap_text(&chunk, wrap_cols);
        if wrapped.len() <= MAX_LINES_PER_SECTION {
            sections.push(DocSection {
                title,
                lines: wrapped,
            });
        } else {
            for (part_idx, part) in wrapped.chunks(MAX_LINES_PER_SECTION).enumerate() {
                sections.push(DocSection {
                    title: format!("{title} ({})", part_idx + 1),
                    lines: part.to_vec(),
                });
            }
        }
    }
    sections
}

pub fn wrap_text(text: &str, max_cols: usize) -> Vec<String> {
    let max_cols = max_cols.max(10);
    let mut out = Vec::new();
    for raw_line in text.lines() {
        if raw_line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut col = 0usize;
        for ch in raw_line.chars() {
            let w = if ch == '\t' {
                2
            } else {
                ch.width().unwrap_or(0)
            };
            if col + w > max_cols && !current.is_empty() {
                out.push(std::mem::take(&mut current));
                col = 0;
            }
            if ch == '\t' {
                current.push_str("  ");
            } else {
                current.push(ch);
            }
            col += w;
        }
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

pub fn search_sections(sections: &[DocSection], query: &str) -> Vec<SearchHit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for (s_idx, sec) in sections.iter().enumerate() {
        for (l_idx, line) in sec.lines.iter().enumerate() {
            if line.to_lowercase().contains(&q) {
                hits.push(SearchHit {
                    section: s_idx,
                    line: l_idx,
                });
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_text_handles_cjk_and_ascii() {
        let lines = wrap_text("Hello世界こんにちはテスト", 10);
        assert!(lines.len() >= 2);
        for line in &lines {
            let width: usize = line.chars().map(|c| c.width().unwrap_or(0)).sum();
            assert!(width <= 10, "line '{line}' exceeded width 10 ({width})");
        }
    }

    #[test]
    fn paginate_and_search_markdown() {
        let md = "# Intro\nHello Cardputer Zero\n\n---\n\n# Second\nRust and Slint rock";
        let (fmt, raw, sections) = load_from_bytes(Some("md"), md.as_bytes(), 44).unwrap();
        assert_eq!(fmt, DocFormat::Markdown);
        assert!(raw.contains("Cardputer Zero"));
        assert_eq!(sections.len(), 2);
        let hits = search_sections(&sections, "slint");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].section, 1);
    }

    #[test]
    fn extract_csv_workbook() {
        let csv = "Name,Role\nAlice,Engineer\nBob,Maker\n";
        let (fmt, _, sections) = load_from_bytes(Some("csv"), csv.as_bytes(), 44).unwrap();
        assert_eq!(fmt, DocFormat::Excel);
        assert!(!sections.is_empty());
        let hits = search_sections(&sections, "Engineer");
        assert_eq!(hits.len(), 1);
    }
}
