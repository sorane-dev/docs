//! Microsoft Project (MSPDI `.xml`, `.mpx`, binary `.mpp` CFB) inspector, Gantt chart SVG renderer, and Markdown exporter.

use std::collections::HashSet;

use chrono::NaiveDate;
use roxmltree::{Document, Node};

use crate::Error;

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectTask {
    pub uid: u32,
    pub id: u32,
    pub name: String,
    pub outline_level: usize,
    pub start: Option<String>,
    pub finish: Option<String>,
    pub percent_complete: u8,
    pub milestone: bool,
    pub summary: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectResource {
    pub uid: u32,
    pub name: String,
    pub group: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSummary {
    pub format_label: String,
    pub title: String,
    pub author: String,
    pub start_date: Option<String>,
    pub finish_date: Option<String>,
    pub tasks: Vec<ProjectTask>,
    pub resources: Vec<ProjectResource>,
    pub assignments_count: usize,
    pub extracted_notes: Vec<String>,
}

/// Returns true when `data` is a Microsoft Project file (MSPDI XML, MPX text, or binary `.mpp` CFB).
/// The most all the streams read from one file may add up to. The directory entries of a CFB file may share their sectors,
/// so a file of a few MB could otherwise have each of thousands of entries read (and scanned) again.
const MAX_TOTAL_STREAM_BYTES: usize = 64 * 1024 * 1024;

pub fn is_ms_project(data: &[u8]) -> bool {
    if data.starts_with(b"MPX,") || data.starts_with(b"MPX;") {
        return true;
    }
    if data.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        if let Ok(cfb) = ibis_ooxml::cfb::Reader::new(std::borrow::Cow::Borrowed(data)) {
            if let Ok(dir) = cfb.directory() {
                let paths: Vec<&str> = dir.iter().map(|e| e.path.as_str()).collect();
                let has_task = paths.iter().any(|p| p.ends_with("TBkndTask"));
                let has_props = paths
                    .iter()
                    .any(|p| *p == "Props" || *p == "Props9" || *p == "Props12" || *p == "Props14");
                let is_office = paths.iter().any(|p| {
                    *p == "WordDocument"
                        || *p == "Workbook"
                        || *p == "PowerPoint Document"
                        || *p == "Quill"
                        || p.starts_with("Quill/")
                });
                return !is_office && (has_task || has_props);
            }
        }
        return false;
    }
    crate::format_util::matches_xml_root(data, |name, namespace| {
        name == "Project"
            && (namespace == "http://schemas.microsoft.com/project"
                || (namespace.is_empty()
                    && String::from_utf8_lossy(&data[..data.len().min(4096)]).contains("<Tasks>")))
    })
}

fn child_text(node: Node<'_, '_>, name: &str) -> Option<String> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn short_date(s: Option<String>) -> Option<String> {
    let raw = s?;
    if raw.len() >= 10 && raw.as_bytes()[4] == b'-' && raw.as_bytes()[7] == b'-' {
        Some(raw[..10].to_string())
    } else {
        Some(raw)
    }
}

fn parse_mspdi_xml(data: &[u8]) -> Result<ProjectSummary, Error> {
    let text = std::str::from_utf8(data)
        .map_err(|_| Error::new("MSPDI XML is not valid UTF-8"))?
        .trim_start_matches('\u{FEFF}');
    let doc = Document::parse(text).map_err(|e| Error::xml("MSPDI XML", e))?;
    let root = doc.root_element();

    let title = child_text(root, "Title")
        .or_else(|| child_text(root, "Name"))
        .unwrap_or_else(|| "Microsoft Project".to_string());
    let author = child_text(root, "Author").unwrap_or_default();
    let start_date = short_date(child_text(root, "StartDate"));
    let finish_date = short_date(child_text(root, "FinishDate"));

    let mut tasks = Vec::new();
    if let Some(tasks_node) = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "Tasks")
    {
        for t in tasks_node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "Task")
        {
            let name = child_text(t, "Name").unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let uid = child_text(t, "UID").and_then(|s| s.parse().ok()).unwrap_or(0);
            let id = child_text(t, "ID").and_then(|s| s.parse().ok()).unwrap_or(0);
            let outline_level = child_text(t, "OutlineLevel")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1);
            let start = short_date(child_text(t, "Start"));
            let finish = short_date(child_text(t, "Finish"));
            let percent_complete = child_text(t, "PercentComplete")
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(0)
                .min(100);
            let milestone = child_text(t, "Milestone").as_deref() == Some("1");
            let summary = child_text(t, "Summary").as_deref() == Some("1");
            tasks.push(ProjectTask {
                uid,
                id,
                name,
                outline_level,
                start,
                finish,
                percent_complete,
                milestone,
                summary,
            });
        }
    }

    let mut resources = Vec::new();
    if let Some(res_node) = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "Resources")
    {
        for r in res_node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "Resource")
        {
            let name = child_text(r, "Name").unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let uid = child_text(r, "UID").and_then(|s| s.parse().ok()).unwrap_or(0);
            let group = child_text(r, "Group");
            resources.push(ProjectResource { uid, name, group });
        }
    }

    let assignments_count = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "Assignments")
        .map(|a| {
            a.children()
                .filter(|n| n.is_element() && n.tag_name().name() == "Assignment")
                .count()
        })
        .unwrap_or(0);

    Ok(ProjectSummary {
        format_label: "MSPDI XML (Microsoft Project XML)".to_string(),
        title,
        author,
        start_date,
        finish_date,
        tasks,
        resources,
        assignments_count,
        extracted_notes: Vec::new(),
    })
}

fn parse_mpx(data: &[u8]) -> Result<ProjectSummary, Error> {
    let text = match std::str::from_utf8(data) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::SHIFT_JIS.decode(data).0.into_owned(),
    };

    let mut title = String::new();
    let mut author = String::new();
    let mut tasks = Vec::new();
    let mut resources = Vec::new();
    let mut next_id = 1u32;

    for line in text.lines() {
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.is_empty() {
            continue;
        }
        match cols[0] {
            "10" => {
                // Project Header: 10, ProjectName, Company, Manager, ...
                if let Some(t) = cols.get(1).filter(|s| !s.is_empty()) {
                    title = (*t).to_string();
                }
                if let Some(a) = cols.get(3).filter(|s| !s.is_empty()) {
                    author = (*a).to_string();
                }
            }
            "50" => {
                // Resource: 50, Name, ...
                if let Some(name) = cols.get(1).filter(|s| !s.is_empty()) {
                    resources.push(ProjectResource {
                        uid: resources.len() as u32 + 1,
                        name: (*name).to_string(),
                        group: cols.get(3).filter(|s| !s.is_empty()).map(|s| (*s).to_string()),
                    });
                }
            }
            "70" => {
                // Task: 70, Name, WBS/ID, OutlineLevel, Duration, Start, Finish, ...
                if let Some(name) = cols.get(1).filter(|s| !s.is_empty()) {
                    let outline = cols
                        .get(3)
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(1);
                    let start = cols.get(5).filter(|s| !s.is_empty()).map(|s| (*s).to_string());
                    let finish = cols.get(6).filter(|s| !s.is_empty()).map(|s| (*s).to_string());
                    let pct = cols
                        .get(7)
                        .and_then(|s| s.trim_end_matches('%').parse::<u8>().ok())
                        .unwrap_or(0)
                        .min(100);
                    tasks.push(ProjectTask {
                        uid: next_id,
                        id: next_id,
                        name: (*name).to_string(),
                        outline_level: outline,
                        start,
                        finish,
                        percent_complete: pct,
                        milestone: false,
                        summary: false,
                    });
                    next_id += 1;
                }
            }
            _ => {}
        }
    }

    if title.is_empty() {
        title = "Microsoft Project (MPX)".to_string();
    }

    Ok(ProjectSummary {
        format_label: "MPX (Microsoft Project Exchange)".to_string(),
        title,
        author,
        start_date: None,
        finish_date: None,
        tasks,
        resources,
        assignments_count: 0,
        extracted_notes: Vec::new(),
    })
}

fn extract_utf16le_strings(bytes: &[u8], min_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = Vec::new();
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        let u = u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let ch = char::from_u32(u as u32);
        let printable = matches!(
            ch,
            Some(c) if (c.is_ascii_graphic() || c == ' ' || ('\u{3000}'..='\u{9FFF}').contains(&c) || ('\u{FF00}'..='\u{FFEF}').contains(&c))
        );
        if printable {
            cur.push(u);
            i += 2;
        } else {
            if cur.len() >= min_chars {
                let s = String::from_utf16_lossy(&cur).trim().to_string();
                if s.chars().count() >= min_chars && seen.insert(s.clone()) {
                    out.push(s);
                }
            }
            cur.clear();
            i += 2;
        }
    }
    out
}

fn decode_mpp_timestamp(raw: u32) -> Option<NaiveDate> {
    let days = raw >> 16;
    let mins = raw & 0xFFFF;
    if !(7305..=25567).contains(&days) || mins > 1440 {
        return None;
    }
    let epoch = NaiveDate::from_ymd_opt(1983, 12, 31)?;
    epoch.checked_add_signed(chrono::Duration::days(days as i64))
}

fn extract_mpp_date_pairs(bytes: &[u8]) -> Vec<(NaiveDate, NaiveDate)> {
    let mut pairs = Vec::new();
    let mut i = 0usize;
    while i + 8 <= bytes.len() && pairs.len() < 120 {
        let a = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let b = u32::from_le_bytes(bytes[i + 4..i + 8].try_into().unwrap());
        if let (Some(d1), Some(d2)) = (decode_mpp_timestamp(a), decode_mpp_timestamp(b)) {
            let span = (d2 - d1).num_days();
            if (0..=3650).contains(&span) {
                pairs.push((d1, d2));
                i += 8;
                continue;
            }
        }
        i += 4;
    }
    pairs
}

fn parse_binary_mpp(data: &[u8]) -> Result<ProjectSummary, Error> {
    let cfb = ibis_ooxml::cfb::Reader::new(std::borrow::Cow::Borrowed(data))
        .map_err(|e| Error::new(format!("Invalid MPP CFB container: {e}")))?;

    let mut extracted_notes = Vec::new();
    let mut task_names = Vec::new();
    let mut resources = Vec::new();
    let mut date_pairs = Vec::new();
    let mut seen = HashSet::new();

    if let Ok(dir) = cfb.directory() {
        let mut remaining = MAX_TOTAL_STREAM_BYTES;
        for entry in dir {
            if entry.is_storage {
                continue;
            }
            let Ok(bytes) = cfb.stream_path_bounded(&entry.path, (4 * 1024 * 1024).min(remaining)) else {
                continue;
            };
            remaining -= bytes.len();
            let upper = entry.path.to_ascii_uppercase();
            if upper.contains("TBKNDTASK") && upper.contains("VAR2DATA") {
                let mut found = extract_utf16le_strings(&bytes, 2);
                if found.is_empty() {
                    // Fallback for ANSI / ASCII-encoded Var2Data in older MPP files
                    let mut cur = Vec::new();
                    for &b in &bytes {
                        if (0x20..=0x7E).contains(&b) {
                            cur.push(b);
                        } else {
                            if cur.len() >= 3 {
                                if let Ok(s) = std::str::from_utf8(&cur) {
                                    found.push(s.trim().to_string());
                                }
                            }
                            cur.clear();
                        }
                    }
                    if cur.len() >= 3 {
                        if let Ok(s) = std::str::from_utf8(&cur) {
                            found.push(s.trim().to_string());
                        }
                    }
                }
                for s in found {
                    if task_names.len() < 200 && !s.is_empty() && !task_names.contains(&s) {
                        task_names.push(s);
                    }
                }
            } else if upper.contains("TBKNDTASK") && upper.contains("FIXED") {
                date_pairs.extend(extract_mpp_date_pairs(&bytes));
            } else if upper.contains("TBKNDRSC") && upper.contains("VAR2DATA") {
                for s in extract_utf16le_strings(&bytes, 2) {
                    if resources.len() < 100 {
                        resources.push(ProjectResource {
                            uid: resources.len() as u32 + 1,
                            name: s,
                            group: None,
                        });
                    }
                }
            } else {
                if upper.contains("TBKNDTASK") {
                    date_pairs.extend(extract_mpp_date_pairs(&bytes));
                }
                for s in extract_utf16le_strings(&bytes, 3) {
                    if extracted_notes.len() < 120 && seen.insert(s.clone()) {
                        extracted_notes.push(s);
                    }
                }
            }
        }
    }

    let mut tasks = Vec::new();
    for (idx, name) in task_names.into_iter().enumerate() {
        let (start, finish, milestone) = match date_pairs.get(idx) {
            Some((s, f)) => (Some(s.to_string()), Some(f.to_string()), s == f),
            None => (None, None, false),
        };
        let id = idx as u32 + 1;
        tasks.push(ProjectTask {
            uid: id,
            id,
            name,
            outline_level: 1,
            start,
            finish,
            percent_complete: 0,
            milestone,
            summary: false,
        });
    }

    let start_date = date_pairs.iter().map(|(s, _)| *s).min().map(|d| d.to_string());
    let finish_date = date_pairs.iter().map(|(_, f)| *f).max().map(|d| d.to_string());

    let title = extracted_notes
        .first()
        .cloned()
        .or_else(|| tasks.first().map(|t| t.name.clone()))
        .unwrap_or_else(|| "Microsoft Project (.mpp)".to_string());

    Ok(ProjectSummary {
        format_label: "Microsoft Project Binary (.mpp / OLE2 CFB)".to_string(),
        title,
        author: String::new(),
        start_date,
        finish_date,
        tasks,
        resources,
        assignments_count: 0,
        extracted_notes,
    })
}

/// Inspects a Microsoft Project file (MSPDI XML, MPX, or binary `.mpp`).
pub fn inspect_ms_project(data: &[u8]) -> Result<ProjectSummary, Error> {
    if data.starts_with(b"MPX,") || data.starts_with(b"MPX;") {
        parse_mpx(data)
    } else if data.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        parse_binary_mpp(data)
    } else {
        parse_mspdi_xml(data)
    }
}

fn parse_naive_date(s: &str) -> Option<NaiveDate> {
    if s.len() >= 10 {
        if let Ok(d) = NaiveDate::parse_from_str(&s[..10], "%Y-%m-%d") {
            return Some(d);
        }
        if let Ok(d) = NaiveDate::parse_from_str(&s[..10], "%Y/%m/%d") {
            return Some(d);
        }
    }
    None
}

use crate::format_util::escape_xml;

/// Renders a Gantt chart SVG for Microsoft Project tasks.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let summary = inspect_ms_project(data)?;
    let dated_tasks: Vec<(&ProjectTask, NaiveDate, NaiveDate)> = summary
        .tasks
        .iter()
        .filter_map(|t| {
            let s = t.start.as_deref().and_then(parse_naive_date)?;
            let f = t
                .finish
                .as_deref()
                .and_then(parse_naive_date)
                .unwrap_or(s);
            Some((t, s, f.max(s)))
        })
        .take(45)
        .collect();

    if dated_tasks.is_empty() {
        return Ok(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string(),
        );
    }

    let min_date = dated_tasks.iter().map(|x| x.1).min().unwrap();
    let max_date = dated_tasks.iter().map(|x| x.2).max().unwrap();
    let total_days = (max_date - min_date).num_days().max(1) as f64;

    let label_w = 260.0;
    let chart_w = 620.0;
    let pad_r = 24.0;
    let vw = label_w + chart_w + pad_r;
    let header_h = 64.0;
    let row_h = 26.0;
    let footer_h = 40.0;
    let vh = header_h + dated_tasks.len() as f64 * row_h + footer_h;

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#f8fafc\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"36\" fill=\"#0f172a\"/>\n\
         <text x=\"14\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[Gantt] {} ({} タスク)</text>\n",
        escape_xml(&summary.title),
        summary.tasks.len()
    );

    // Date axis header & vertical grid lines
    let mid_date = min_date + chrono::Duration::days((total_days / 2.0) as i64);
    for (frac, label) in [
        (0.0, min_date.to_string()),
        (0.5, mid_date.to_string()),
        (1.0, max_date.to_string()),
    ] {
        let gx = label_w + chart_w * frac;
        let anchor = if frac == 0.0 {
            "start"
        } else if frac == 1.0 {
            "end"
        } else {
            "middle"
        };
        out.push_str(&format!(
            "<line x1=\"{gx:.1}\" y1=\"42\" x2=\"{gx:.1}\" y2=\"{:.1}\" stroke=\"#cbd5e1\" stroke-width=\"1\" stroke-dasharray=\"3,3\"/>\n\
             <text x=\"{gx:.1}\" y=\"56\" font-family=\"sans-serif\" font-size=\"10\" text-anchor=\"{anchor}\" fill=\"#475569\">{label}</text>\n",
            vh - footer_h
        ));
    }

    for (idx, (task, s, f)) in dated_tasks.iter().enumerate() {
        let y = header_h + idx as f64 * row_h;
        if idx % 2 == 0 {
            out.push_str(&format!(
                "<rect x=\"0\" y=\"{y:.1}\" width=\"{vw:.1}\" height=\"{row_h:.1}\" fill=\"#ffffff\"/>\n"
            ));
        }

        let indent = (task.outline_level.saturating_sub(1).min(4)) as f64 * 12.0;
        let name_trunc: String = task.name.chars().take(26).collect();
        let weight = if task.summary { "bold" } else { "normal" };
        out.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"{weight}\" fill=\"#0f172a\">{}</text>\n",
            12.0 + indent,
            y + 17.0,
            escape_xml(&name_trunc)
        ));

        let start_days = (*s - min_date).num_days() as f64;
        let dur_days = (*f - *s).num_days().max(0) as f64;
        let bx = label_w + (start_days / total_days) * chart_w;

        if task.milestone {
            let cy = y + row_h * 0.5;
            out.push_str(&format!(
                "<polygon points=\"{bx:.1},{:.1} {:.1},{cy:.1} {bx:.1},{:.1} {:.1},{cy:.1}\" fill=\"#d97706\" stroke=\"#92400e\" stroke-width=\"1\"/>\n",
                cy - 6.0,
                bx + 6.0,
                cy + 6.0,
                bx - 6.0
            ));
        } else {
            let bw = ((dur_days / total_days) * chart_w).max(8.0);
            let by = y + 6.0;
            let bh = row_h - 12.0;
            let (bg, fg) = if task.summary {
                ("#cbd5e1", "#334155")
            } else {
                ("#bfdbfe", "#2563eb")
            };
            out.push_str(&format!(
                "<rect x=\"{bx:.1}\" y=\"{by:.1}\" width=\"{bw:.1}\" height=\"{bh:.1}\" rx=\"3\" fill=\"{bg}\"/>\n"
            ));
            let pw = bw * (task.percent_complete as f64 / 100.0);
            if pw > 1.0 {
                out.push_str(&format!(
                    "<rect x=\"{bx:.1}\" y=\"{by:.1}\" width=\"{pw:.1}\" height=\"{bh:.1}\" rx=\"3\" fill=\"{fg}\"/>\n"
                ));
            }
            out.push_str(&format!(
                "<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"9\" fill=\"#475569\">{}%</text>\n",
                bx + bw + 4.0,
                y + 16.0,
                task.percent_complete
            ));
        }
    }

    // Legend
    let ly = vh - 26.0;
    out.push_str(&format!(
        "<rect x=\"12\" y=\"{ly:.1}\" width=\"12\" height=\"10\" rx=\"2\" fill=\"#2563eb\"/>\n\
         <text x=\"28\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"10\" fill=\"#334155\">通常タスク(進捗)</text>\n\
         <rect x=\"130\" y=\"{ly:.1}\" width=\"12\" height=\"10\" rx=\"2\" fill=\"#334155\"/>\n\
         <text x=\"146\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"10\" fill=\"#334155\">サマリタスク</text>\n\
         <polygon points=\"240,{:.1} 245,{:.1} 240,{:.1} 235,{:.1}\" fill=\"#d97706\"/>\n\
         <text x=\"252\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"10\" fill=\"#334155\">マイルストーン</text>\n",
        ly + 9.0,
        ly + 9.0,
        ly,
        ly + 5.0,
        ly + 10.0,
        ly + 5.0,
        ly + 9.0
    ));

    out.push_str("</svg>\n");
    Ok(out)
}

/// Renders a Microsoft Project file as a structured Markdown summary.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_ms_project(data)?;
    let mut out = format!("# {}\n\n", s.title);
    out.push_str("## プロジェクト概要\n\n");
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    out.push_str(&format!("| 形式 | {} |\n", s.format_label));
    if !s.author.is_empty() {
        out.push_str(&format!("| 作成者 | {} |\n", s.author));
    }
    if let Some(st) = &s.start_date {
        out.push_str(&format!("| 開始日 | {st} |\n"));
    }
    if let Some(fn_) = &s.finish_date {
        out.push_str(&format!("| 終了日 | {fn_} |\n"));
    }
    out.push_str(&format!("| タスク数 | {} |\n", s.tasks.len()));
    out.push_str(&format!("| リソース数 | {} |\n", s.resources.len()));
    if s.assignments_count > 0 {
        out.push_str(&format!("| 割当数 | {} |\n", s.assignments_count));
    }
    out.push('\n');

    if !s.tasks.is_empty() {
        out.push_str("## タスク (WBS) 一覧\n\n");
        out.push_str("| ID | タスク名 | 開始日 | 終了日 | 進捗 | 種別 |\n| ---: | --- | --- | --- | ---: | --- |\n");
        for t in s.tasks.iter().take(200) {
            let indent = "　".repeat(t.outline_level.saturating_sub(1).min(4));
            let kind = if t.milestone {
                "マイルストーン"
            } else if t.summary {
                "サマリ"
            } else {
                "タスク"
            };
            out.push_str(&format!(
                "| {} | {}{} | {} | {} | {}% | {} |\n",
                t.id,
                indent,
                t.name.replace('|', "\\|"),
                t.start.as_deref().unwrap_or(""),
                t.finish.as_deref().unwrap_or(""),
                t.percent_complete,
                kind
            ));
        }
        out.push('\n');
    }

    if !s.resources.is_empty() {
        out.push_str("## リソース一覧\n\n");
        out.push_str("| UID | リソース名 | グループ |\n| ---: | --- | --- |\n");
        for r in &s.resources {
            out.push_str(&format!(
                "| {} | {} | {} |\n",
                r.uid,
                r.name.replace('|', "\\|"),
                r.group.as_deref().unwrap_or("")
            ));
        }
        out.push('\n');
    }

    if !s.extracted_notes.is_empty() {
        out.push_str("## 抽出テキスト (バイナリ MPP)\n\n");
        for line in &s.extracted_notes {
            out.push_str(&format!("- {}\n", line.replace('\n', " ")));
        }
    }

    Ok(out)
}

/// Builds multi-sheet Markdown (`<!-- xlsx-sheet ... -->`) for Excel Workbook conversion.
pub fn to_workbook_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_ms_project(data)?;
    let mut wb = String::new();

    // Sheet 1: WBS Tasks (with live Excel formulas for duration days, status, and totals)
    wb.push_str("<!-- xlsx-sheet {\"name\":\"WBSタスク\"} -->\n\n");
    wb.push_str("| ID | 階層 | タスク名 | 開始日 | 終了日 | 日数 | 進捗(%) | ステータス | 種別 |\n| ---: | ---: | --- | --- | --- | ---: | ---: | --- | --- |\n");
    if s.tasks.is_empty() {
        wb.push_str("| 1 | 1 | (タスクデータなし) | | | =IF(AND(D2<>\"\",E2<>\"\"),DATEVALUE(E2)-DATEVALUE(D2)+1,0) | 0 | =IF(G2>=100,\"完了\",IF(G2>0,\"進行中\",\"未着手\")) | タスク |\n");
    } else {
        for (idx, t) in s.tasks.iter().enumerate() {
            let row = idx + 2;
            let kind = if t.milestone {
                "マイルストーン"
            } else if t.summary {
                "サマリ"
            } else {
                "タスク"
            };
            wb.push_str(&format!(
                "| {} | {} | {} | {} | {} | =IF(AND(D{row}<>\"\",E{row}<>\"\"),DATEVALUE(E{row})-DATEVALUE(D{row})+1,0) | {} | =IF(G{row}>=100,\"完了\",IF(G{row}>0,\"進行中\",\"未着手\")) | {} |\n",
                t.id,
                t.outline_level,
                t.name.replace('|', "\\|"),
                t.start.as_deref().unwrap_or(""),
                t.finish.as_deref().unwrap_or(""),
                t.percent_complete,
                kind
            ));
        }
        let last_row = s.tasks.len() + 1;
        wb.push_str(&format!(
            "| | | 合計 / 平均 | | | =SUM(F2:F{last_row}) | =AVERAGE(G2:G{last_row}) | =COUNTA(C2:C{last_row}) | サマリ行 |\n"
        ));
    }
    wb.push('\n');

    // Sheet 2: Resources
    wb.push_str("<!-- xlsx-sheet {\"name\":\"リソース\"} -->\n\n");
    wb.push_str("| UID | リソース名 | グループ |\n| ---: | --- | --- |\n");
    if s.resources.is_empty() {
        wb.push_str("| | (リソースなし) | |\n");
    } else {
        for r in &s.resources {
            wb.push_str(&format!(
                "| {} | {} | {} |\n",
                r.uid,
                r.name.replace('|', "\\|"),
                r.group.as_deref().unwrap_or("")
            ));
        }
    }
    wb.push('\n');

    // Sheet 3: Project Summary
    wb.push_str("<!-- xlsx-sheet {\"name\":\"プロジェクト概要\"} -->\n\n");
    wb.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    wb.push_str(&format!("| タイトル | {} |\n", s.title.replace('|', "\\|")));
    wb.push_str(&format!("| 形式 | {} |\n", s.format_label.replace('|', "\\|")));
    wb.push_str(&format!("| 作成者 | {} |\n", s.author.replace('|', "\\|")));
    wb.push_str(&format!(
        "| 開始日 | {} |\n",
        s.start_date.as_deref().unwrap_or("")
    ));
    wb.push_str(&format!(
        "| 終了日 | {} |\n",
        s.finish_date.as_deref().unwrap_or("")
    ));
    wb.push_str(&format!("| タスク数 | {} |\n", s.tasks.len()));
    wb.push_str(&format!("| リソース数 | {} |\n\n", s.resources.len()));

    Ok(wb)
}

/// Opens a Microsoft Project file as a multi-sheet [`crate::Opened`] Workbook.
pub fn open_workbook(data: &[u8]) -> Result<crate::Opened, Error> {
    let wb_md = to_workbook_markdown(data)?;
    crate::markdown::open_markdown_workbook(wb_md.into_bytes())
}

/// Converts a Microsoft Project file directly into `.xlsx` bytes.
pub fn to_xlsx_bytes(data: &[u8]) -> Result<Vec<u8>, Error> {
    let wb_md = to_workbook_markdown(data)?;
    crate::markdown::import_markdown_to_xlsx_bytes(wb_md.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mspdi_xml_and_renders_gantt_svg_and_markdown() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Title>庁舎改修工程表</Title>
  <Author>施設課</Author>
  <StartDate>2026-04-01T08:00:00</StartDate>
  <FinishDate>2026-06-30T17:00:00</FinishDate>
  <Tasks>
    <Task><UID>1</UID><ID>1</ID><Name>全体工程</Name><OutlineLevel>1</OutlineLevel><Start>2026-04-01T08:00:00</Start><Finish>2026-06-30T17:00:00</Finish><PercentComplete>50</PercentComplete><Summary>1</Summary></Task>
    <Task><UID>2</UID><ID>2</ID><Name>基本設計</Name><OutlineLevel>2</OutlineLevel><Start>2026-04-01T08:00:00</Start><Finish>2026-05-15T17:00:00</Finish><PercentComplete>100</PercentComplete></Task>
    <Task><UID>3</UID><ID>3</ID><Name>完了検査</Name><OutlineLevel>2</OutlineLevel><Start>2026-06-30T08:00:00</Start><Finish>2026-06-30T17:00:00</Finish><PercentComplete>0</PercentComplete><Milestone>1</Milestone></Task>
  </Tasks>
  <Resources>
    <Resource><UID>1</UID><Name>設計担当A</Name><Group>技術部</Group></Resource>
  </Resources>
</Project>"#;

        assert!(is_ms_project(xml.as_bytes()));
        let summary = inspect_ms_project(xml.as_bytes()).expect("inspect_ms_project");
        assert_eq!(summary.title, "庁舎改修工程表");
        assert_eq!(summary.tasks.len(), 3);
        assert_eq!(summary.resources.len(), 1);

        let md = to_markdown(xml.as_bytes()).expect("to_markdown");
        assert!(md.contains("庁舎改修工程表"));
        assert!(md.contains("基本設計"));
        assert!(md.contains("マイルストーン"));

        let svg = to_svg(xml.as_bytes()).expect("to_svg");
        assert!(svg.contains("[Gantt] 庁舎改修工程表"));
        assert!(svg.contains("<polygon"));
        assert!(svg.contains("100%"));
    }

    #[test]
    fn parses_mpx_exchange_format() {
        let mpx = "MPX,Microsoft Project,4.0,ANSI\n10,年度計画,自治体,企画課\n50,担当者A,,企画\n70,要件定義,1,1,10d,2026-04-01,2026-04-15,60%\n";
        assert!(is_ms_project(mpx.as_bytes()));
        let svg = to_svg(mpx.as_bytes()).expect("mpx svg");
        assert!(svg.contains("要件定義"));
    }

    #[test]
    fn parses_binary_mpp_cfb_to_gantt_svg() {
        let mut var2 = Vec::new();
        for u in "基本設計\0詳細設計\0".encode_utf16() {
            var2.extend_from_slice(&u.to_le_bytes());
        }
        // Encode two MS Project date pairs: (15432 days, 15462 days) and (15463 days, 15490 days)
        let mut fixed = Vec::new();
        for days in [15432u32, 15462u32, 15463u32, 15490u32] {
            let ts = (days << 16) + 480;
            fixed.extend_from_slice(&ts.to_le_bytes());
        }
        let mpp = ibis_ooxml::cfb::write(&[
            ibis_ooxml::cfb::Item::storage("TBkndTask"),
            ibis_ooxml::cfb::Item::stream("TBkndTask/Var2Data", var2),
            ibis_ooxml::cfb::Item::stream("TBkndTask/FixedData", fixed),
            ibis_ooxml::cfb::Item::stream("Props12", vec![0u8; 16]),
        ]);
        assert!(is_ms_project(&mpp));
        let summary = inspect_ms_project(&mpp).expect("inspect mpp");
        assert_eq!(summary.tasks.len(), 2);
        assert_eq!(summary.tasks[0].name, "基本設計");
        assert!(summary.tasks[0].start.is_some());

        let svg = to_svg(&mpp).expect("mpp gantt svg");
        assert!(svg.contains("[Gantt]"));
        assert!(svg.contains("基本設計"));
        assert!(svg.contains("詳細設計"));
    }

    #[test]
    fn converts_mspdi_to_multisheet_workbook_and_xlsx() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Project xmlns="http://schemas.microsoft.com/project">
  <Title>自治体システム更新</Title>
  <Tasks>
    <Task><UID>1</UID><ID>1</ID><Name>調達仕様書</Name><Start>2026-04-01T08:00:00</Start><Finish>2026-04-20T17:00:00</Finish><PercentComplete>80</PercentComplete></Task>
  </Tasks>
  <Resources>
    <Resource><UID>1</UID><Name>情報政策課</Name><Group>DX推進</Group></Resource>
  </Resources>
</Project>"#;
        let opened = open_workbook(xml.as_bytes()).expect("open_workbook");
        assert_eq!(crate::Kind::of(&opened.presentation), crate::Kind::Workbook);
        let wb = opened.presentation.workbook.as_ref().expect("workbook");
        assert_eq!(wb.sheets.len(), 3);
        assert_eq!(wb.sheets[0].name, "WBSタスク");
        assert_eq!(wb.sheets[1].name, "リソース");
        assert_eq!(wb.sheets[2].name, "プロジェクト概要");

        let xlsx = to_xlsx_bytes(xml.as_bytes()).expect("to_xlsx_bytes");
        assert!(xlsx.starts_with(b"PK\x03\x04"));
    }
}
