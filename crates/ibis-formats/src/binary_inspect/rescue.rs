// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) masanork
//! Pure-Rust, Wasm-compatible format sniffing, container inspection (CFB/OLE, ZIP),
//! encoding-aware hex dump, string extraction, and scalar data inspector.
use super::*;

/// Rescue or normalization action for mismatched, legacy-encoded, or damaged files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RescueActionKind {
    FixExtension,
    ConvertToUtf8,
    HtmlTableToCsv,
    ExtractContainerText,
}

/// Recommended rescue action presented to the user or AI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RescueSuggestion {
    pub kind: RescueActionKind,
    pub label: String,
    pub description: String,
    pub suggested_filename: String,
}

/// Output bytes and metadata produced by [`execute_rescue`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RescuedArtifact {
    pub suggested_filename: String,
    pub bytes: Vec<u8>,
    pub summary: String,
}

fn stem_of(filename: &str) -> &str {
    match filename.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => filename,
    }
}

fn decode_text_bytes(data: &[u8]) -> Option<String> {
    if let Some((_, text)) = detect_text_encoding(data) {
        return Some(text);
    }
    if let Ok(s) = std::str::from_utf8(data) {
        return Some(s.to_string());
    }
    None
}

fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .trim()
        .to_string()
}

fn html_tables_to_csv(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut rows_out: Vec<String> = Vec::new();
    let mut pos = 0usize;
    while let Some(tr_rel) = lower[pos..].find("<tr") {
        let tr_start = pos + tr_rel;
        let Some(tr_gt) = lower[tr_start..].find('>') else {
            break;
        };
        let row_body_start = tr_start + tr_gt + 1;
        let row_end = lower[row_body_start..]
            .find("</tr>")
            .map(|e| row_body_start + e)
            .unwrap_or(html.len());
        let row_html = &html[row_body_start..row_end];
        let row_lower = &lower[row_body_start..row_end];

        let mut cells: Vec<String> = Vec::new();
        let mut cpos = 0usize;
        while cpos < row_lower.len() {
            let td_off = row_lower[cpos..].find("<td");
            let th_off = row_lower[cpos..].find("<th");
            let next = match (td_off, th_off) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let Some(rel) = next else {
                break;
            };
            let cell_start = cpos + rel;
            let Some(gt) = row_lower[cell_start..].find('>') else {
                break;
            };
            let val_start = cell_start + gt + 1;
            let end_td = row_lower[val_start..].find("</td>");
            let end_th = row_lower[val_start..].find("</th>");
            let val_end = match (end_td, end_th) {
                (Some(a), Some(b)) => val_start + a.min(b),
                (Some(a), None) => val_start + a,
                (None, Some(b)) => val_start + b,
                (None, None) => row_html.len(),
            };
            let text = strip_html_tags(&row_html[val_start..val_end]);
            let escaped = if text.contains(',') || text.contains('"') || text.contains('\n') {
                format!("\"{}\"", text.replace('"', "\"\""))
            } else {
                text
            };
            cells.push(escaped);
            cpos = val_end.saturating_add(5).min(row_lower.len());
        }
        if !cells.is_empty() {
            rows_out.push(cells.join(","));
        }
        pos = row_end.saturating_add(5).min(html.len());
    }
    (!rows_out.is_empty()).then(|| rows_out.join("\n"))
}

/// Suggest rescue or normalization actions for a file based on [`SniffResult`].
pub fn suggest_rescue_actions(
    data: &[u8],
    sniff: &SniffResult,
    filename: Option<&str>,
) -> Vec<RescueSuggestion> {
    let base = stem_of(filename.unwrap_or("rescued"));
    let mut out = Vec::new();

    if sniff.format == DetectedFormat::Html {
        if let Some(text) = decode_text_bytes(data) {
            let low = text.to_ascii_lowercase();
            if low.contains("<table") && low.contains("<tr") {
                out.push(RescueSuggestion {
                    kind: RescueActionKind::HtmlTableToCsv,
                    label: "HTMLテーブルを UTF-8 CSV に変換".to_string(),
                    description: "偽装/HTML形式の表データを正規の UTF-8 CSV として抽出します".to_string(),
                    suggested_filename: format!("{base}.rescued.csv"),
                });
            }
        }
    }

    if let Some(enc) = sniff.encoding_guess {
        if !enc.starts_with("UTF-8") {
            let ext = sniff
                .format
                .expected_extensions()
                .first()
                .copied()
                .unwrap_or("txt");
            out.push(RescueSuggestion {
                kind: RescueActionKind::ConvertToUtf8,
                label: format!("{enc} → UTF-8 に変換"),
                description: "文字化け防止のため UTF-8 (BOMなし) へ正規化します".to_string(),
                suggested_filename: format!("{base}.utf8.{ext}"),
            });
        }
    }

    if sniff.extension_mismatch {
        if let Some(ext) = sniff.format.expected_extensions().first() {
            out.push(RescueSuggestion {
                kind: RescueActionKind::FixExtension,
                label: format!("正しい拡張子 (.{ext}) で保存"),
                description: format!("中身 ({}) に合わせた拡張子へ正規化します", sniff.label),
                suggested_filename: format!("{base}.fixed.{ext}"),
            });
        }
    }

    if data.starts_with(b"PK\x03\x04")
        || data.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
    {
        out.push(RescueSuggestion {
            kind: RescueActionKind::ExtractContainerText,
            label: "コンテナ内テキストを救出 (.md)".to_string(),
            description: "読めるエントリ/ストリームから可読文字列を抽出します".to_string(),
            suggested_filename: format!("{base}.rescued.md"),
        });
    }

    out
}

/// Execute a rescue or normalization action on `data`.
pub fn execute_rescue(
    data: &[u8],
    sniff: &SniffResult,
    kind: RescueActionKind,
    original_name: &str,
) -> Result<RescuedArtifact, String> {
    let base = stem_of(original_name);
    match kind {
        RescueActionKind::FixExtension => {
            let ext = sniff
                .format
                .expected_extensions()
                .first()
                .copied()
                .ok_or_else(|| "No expected extension for this format".to_string())?;
            Ok(RescuedArtifact {
                suggested_filename: format!("{base}.fixed.{ext}"),
                bytes: data.to_vec(),
                summary: format!("Saved with normalized extension .{ext} ({} bytes)", data.len()),
            })
        }
        RescueActionKind::ConvertToUtf8 => {
            let text = decode_text_bytes(data)
                .ok_or_else(|| "Could not decode input as text".to_string())?;
            let ext = sniff
                .format
                .expected_extensions()
                .first()
                .copied()
                .unwrap_or("txt");
            let bytes = text.into_bytes();
            let len = bytes.len();
            Ok(RescuedArtifact {
                suggested_filename: format!("{base}.utf8.{ext}"),
                bytes,
                summary: format!("Converted to UTF-8 ({len} bytes)"),
            })
        }
        RescueActionKind::HtmlTableToCsv => {
            let text = decode_text_bytes(data)
                .ok_or_else(|| "Could not decode HTML bytes as text".to_string())?;
            let csv = html_tables_to_csv(&text)
                .ok_or_else(|| "No <table><tr><td> cells found in HTML".to_string())?;
            let bytes = csv.into_bytes();
            let len = bytes.len();
            Ok(RescuedArtifact {
                suggested_filename: format!("{base}.rescued.csv"),
                bytes,
                summary: format!("Extracted HTML table to UTF-8 CSV ({len} bytes)"),
            })
        }
        RescueActionKind::ExtractContainerText => {
            let mut md = format!("# Rescued Content: {original_name}\n\n");
            if let Some(c) = inspect_container(data) {
                md.push_str(&format!("Container: {} ({} entries)\n\n", c.container_kind, c.entries.len()));
                for entry in c.entries.iter().filter(|e| !e.is_dir && e.size > 0).take(24) {
                    if let Ok(inner) = extract_container_entry(data, &entry.path, 512 * 1024) {
                        let strs = extract_strings(&inner, 4, 30);
                        if !strs.is_empty() {
                            md.push_str(&format!("## {}\n", entry.path));
                            for s in strs {
                                md.push_str(&format!("- {}\n", s.value));
                            }
                            md.push('\n');
                        }
                    }
                }
            } else {
                let strs = extract_strings(data, 4, 100);
                for s in strs {
                    md.push_str(&format!("- {}\n", s.value));
                }
            }
            let bytes = md.into_bytes();
            let len = bytes.len();
            Ok(RescuedArtifact {
                suggested_filename: format!("{base}.rescued.md"),
                bytes,
                summary: format!("Extracted container readable strings ({len} bytes)"),
            })
        }
    }
}

