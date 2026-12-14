// SPDX-License-Identifier: AGPL-3.0-only
//! Structured previews for Jupyter Notebooks (`.ipynb`), TOML (`.toml`),
//! and JSON Schema / OpenAPI specifications.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::visual::{
    CalloutTone, PreviewBlock, PreviewSummary, TableCellValue, ValueKind, summarize_blocks,
};
use super::{Field, json_fields, push};

// ============================================================================
// 1. Jupyter Notebook (`.ipynb`)
// ============================================================================

pub(super) fn read_ipynb(
    bytes: &[u8],
    byte_size: usize,
) -> Result<(Vec<Field>, PreviewSummary, Vec<PreviewBlock>), String> {
    let data: Value = serde_json::from_slice(bytes).map_err(|_| "Invalid .ipynb JSON")?;
    let Some(cells) = data.get("cells").and_then(Value::as_array) else {
        return Err("Invalid .ipynb: missing `cells` array".into());
    };

    let mut fields = Vec::new();
    let mut blocks = Vec::new();
    let mut warnings = Vec::new();

    let lang = data
        .pointer("/metadata/kernelspec/language")
        .or_else(|| data.pointer("/metadata/language_info/name"))
        .and_then(Value::as_str)
        .unwrap_or("python")
        .to_string();
    let kernel_name = data
        .pointer("/metadata/kernelspec/display_name")
        .and_then(Value::as_str)
        .unwrap_or(&lang)
        .to_string();
    let nbformat = format!(
        "{}.{}",
        data.get("nbformat").and_then(Value::as_u64).unwrap_or(4),
        data.get("nbformat_minor")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    );

    let mut code_cells = 0usize;
    let mut md_cells = 0usize;
    let mut raw_cells = 0usize;
    let mut output_count = 0usize;
    let mut error_count = 0usize;

    for cell in cells {
        match cell.get("cell_type").and_then(Value::as_str) {
            Some("code") => {
                code_cells += 1;
                if let Some(outs) = cell.get("outputs").and_then(Value::as_array) {
                    output_count += outs.len();
                    error_count += outs
                        .iter()
                        .filter(|o| o.get("output_type").and_then(Value::as_str) == Some("error"))
                        .count();
                }
            }
            Some("markdown") => md_cells += 1,
            _ => raw_cells += 1,
        }
    }

    if error_count > 0 {
        let msg = format!("{error_count} code cell(s) recorded execution errors.");
        warnings.push(msg.clone());
        blocks.push(PreviewBlock::Callout {
            tone: CalloutTone::Danger,
            title: "Notebook execution errors".into(),
            body: msg,
        });
    }

    let _ = push(&mut fields, "/metadata/kernel", "kernel", kernel_name.clone());
    let _ = push(&mut fields, "/nbformat", "nbformat", nbformat.clone());

    blocks.push(PreviewBlock::Table {
        title: Some("Notebook Summary".into()),
        depth: 0,
        headers: vec!["Property".into(), "Value".into()],
        rows: vec![
            vec![
                TableCellValue {
                    text: "Kernel / Language".into(),
                    kind: ValueKind::Attribute,
                },
                TableCellValue {
                    text: format!("{kernel_name} ({lang})"),
                    kind: ValueKind::String,
                },
            ],
            vec![
                TableCellValue {
                    text: "Format".into(),
                    kind: ValueKind::Attribute,
                },
                TableCellValue {
                    text: format!("nbformat {nbformat}"),
                    kind: ValueKind::String,
                },
            ],
            vec![
                TableCellValue {
                    text: "Cells".into(),
                    kind: ValueKind::Attribute,
                },
                TableCellValue {
                    text: format!(
                        "{} total ({md_cells} markdown, {code_cells} code, {raw_cells} raw)",
                        cells.len()
                    ),
                    kind: ValueKind::String,
                },
            ],
            vec![
                TableCellValue {
                    text: "Outputs / Errors".into(),
                    kind: ValueKind::Attribute,
                },
                TableCellValue {
                    text: format!("{output_count} outputs, {error_count} errors"),
                    kind: if error_count > 0 {
                        ValueKind::Boolean
                    } else {
                        ValueKind::Number
                    },
                },
            ],
        ],
    });

    for (idx, cell) in cells.iter().take(100).enumerate() {
        let cell_no = idx + 1;
        let ctype = cell
            .get("cell_type")
            .and_then(Value::as_str)
            .unwrap_or("raw");
        let src = join_nb_lines(cell.get("source"));
        let exec_badge = cell
            .get("execution_count")
            .and_then(Value::as_u64)
            .map(|n| format!("In [{n}]"));

        if fields.len() < super::MAX_FIELDS {
            let _ = push(
                &mut fields,
                &format!("/cells/{idx}/source"),
                &format!("cell_{cell_no}_{ctype}"),
                src.clone(),
            );
        }

        blocks.push(PreviewBlock::Section {
            title: format!("Cell #{cell_no} ({ctype})"),
            badge: exec_badge,
            depth: 0,
        });

        let role = match ctype {
            "markdown" => "system",
            "code" => "user",
            _ => "developer",
        };
        blocks.push(PreviewBlock::ChatTurn {
            role: role.into(),
            content: src,
            tool_calls: None,
            depth: 1,
        });

        if let Some(outs) = cell.get("outputs").and_then(Value::as_array) {
            for out in outs.iter().take(10) {
                let otype = out
                    .get("output_type")
                    .and_then(Value::as_str)
                    .unwrap_or("output");
                match otype {
                    "error" => {
                        let ename = out
                            .get("ename")
                            .and_then(Value::as_str)
                            .unwrap_or("Error");
                        let evalue = out
                            .get("evalue")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        blocks.push(PreviewBlock::Callout {
                            tone: CalloutTone::Danger,
                            title: ename.into(),
                            body: evalue.into(),
                        });
                    }
                    "stream" => {
                        let txt = join_nb_lines(out.get("text"));
                        if !txt.trim().is_empty() {
                            blocks.push(PreviewBlock::ChatTurn {
                                role: "assistant".into(),
                                content: txt,
                                tool_calls: None,
                                depth: 1,
                            });
                        }
                    }
                    _ => {
                        if let Some(data_obj) = out.get("data").and_then(Value::as_object) {
                            let plain = join_nb_lines(data_obj.get("text/plain"));
                            let has_img = data_obj.contains_key("image/png")
                                || data_obj.contains_key("image/jpeg")
                                || data_obj.contains_key("image/svg+xml");
                            let content = match (plain.trim().is_empty(), has_img) {
                                (false, true) => format!("{plain}\n[Embedded chart/image output]"),
                                (false, false) => plain,
                                (true, true) => "[Embedded chart/image output]".into(),
                                (true, false) => "(rich output)".into(),
                            };
                            blocks.push(PreviewBlock::ChatTurn {
                                role: "assistant".into(),
                                content,
                                tool_calls: None,
                                depth: 1,
                            });
                        }
                    }
                }
            }
        }
    }

    let summary = summarize_blocks(
        byte_size,
        fields.len(),
        &blocks,
        Some(format!("Jupyter Notebook ({lang})")),
        warnings,
    );
    Ok((fields, summary, blocks))
}

fn join_nb_lines(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

// ============================================================================
// 2. Pure-Rust TOML Parser (`.toml`) -> `serde_json::Value`
// ============================================================================

pub(super) fn parse_toml_to_value(src: &str) -> Result<Value, String> {
    let bytes = src.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        let allowed = b == b'\t' || b == b'\n' || (b == b'\r' && bytes.get(idx + 1) == Some(&b'\n'));
        if !allowed && (b < 0x20 || b == 0x7F) {
            return Err("Forbidden control character in TOML".into());
        }
    }
    fn toml_trim(s: &str) -> &str {
        s.trim_matches(|c| c == ' ' || c == '\t')
    }
    let mut root = Map::new();
    let mut current_path: Vec<String> = Vec::new();
    let mut current_is_array = false;
    let mut defined_tables: std::collections::HashSet<Vec<String>> = std::collections::HashSet::new();
    let mut array_tables: std::collections::HashSet<Vec<String>> = std::collections::HashSet::new();
    let mut dotted_tables: std::collections::HashSet<Vec<String>> = std::collections::HashSet::new();
    let mut sealed_paths: std::collections::HashSet<Vec<String>> = std::collections::HashSet::new();
    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let stripped = toml_trim(strip_toml_comment(lines[i]));
        if stripped.is_empty() {
            i += 1;
            continue;
        }
        // Array of tables `[[a.b]]`
        if stripped.starts_with("[[") {
            if !stripped.ends_with("]]") || stripped.len() < 4 {
                return Err(format!("Invalid TOML array-of-tables header at line {}", i + 1));
            }
            let inner = &stripped[2..stripped.len() - 2];
            current_path = split_toml_key_path(inner)?;
            if defined_tables.contains(&current_path)
                || dotted_tables.contains(&current_path)
                || (1..=current_path.len()).any(|k| sealed_paths.contains(&current_path[..k]))
            {
                return Err(format!("Cannot redefine table as array of tables at line {}", i + 1));
            }
            defined_tables.retain(|p| !(p.len() > current_path.len() && p.starts_with(&current_path)));
            dotted_tables.retain(|p| !(p.len() > current_path.len() && p.starts_with(&current_path)));
            sealed_paths.retain(|p| !(p.len() > current_path.len() && p.starts_with(&current_path)));
            array_tables.insert(current_path.clone());
            current_is_array = true;
            ensure_toml_table_array_item(&mut root, &current_path)?;
            i += 1;
            continue;
        }
        // Table `[a.b]`
        if stripped.starts_with('[') {
            if !stripped.ends_with(']') || stripped.len() < 2 {
                return Err(format!("Invalid TOML table header at line {}", i + 1));
            }
            let inner = &stripped[1..stripped.len() - 1];
            current_path = split_toml_key_path(inner)?;
            if !defined_tables.insert(current_path.clone())
                || array_tables.contains(&current_path)
                || dotted_tables.contains(&current_path)
                || (1..=current_path.len()).any(|k| sealed_paths.contains(&current_path[..k]))
            {
                return Err(format!("Duplicate or invalid TOML table header at line {}", i + 1));
            }
            current_is_array = false;
            ensure_toml_table(&mut root, &current_path)?;
            i += 1;
            continue;
        }
        // Key = Value (supporting multi-line `[...]`, `{...}`, `"""..."""`, `'''...'''`)
        let Some((raw_k, raw_v)) = split_toml_kv(stripped) else {
            return Err(format!("Invalid TOML syntax at line {}", i + 1));
        };
        let key_parts = split_toml_key_path(raw_k)?;

        let mut val_buf = toml_trim(raw_v).to_string();
        let mut need_raw_multiline = toml_has_unclosed_multiline_string(lines[i]);
        while (need_raw_multiline || !toml_brackets_balanced(&val_buf)) && i + 1 < lines.len() {
            i += 1;
            if need_raw_multiline {
                val_buf.push('\n');
                val_buf.push_str(lines[i]);
                need_raw_multiline = toml_has_unclosed_multiline_string(&val_buf);
                if !need_raw_multiline {
                    val_buf = strip_toml_comment_multiline(&val_buf).trim_end_matches(|c| c == ' ' || c == '\t').to_string();
                }
            } else {
                let next_line = toml_trim(strip_toml_comment(lines[i]));
                if !next_line.is_empty() {
                    val_buf.push('\n');
                    val_buf.push_str(next_line);
                }
                need_raw_multiline = toml_has_unclosed_multiline_string(&val_buf);
            }
        }
        if need_raw_multiline || !toml_brackets_balanced(&val_buf) {
            return Err(format!("Unclosed TOML value at line {}", i + 1));
        }

        // Check dotted-key traversal against defined/array/sealed tables
        for prefix_len in 1..key_parts.len() {
            let mut full = current_path.clone();
            full.extend(key_parts[..prefix_len].iter().cloned());
            if defined_tables.contains(&full) || array_tables.contains(&full) || sealed_paths.contains(&full) {
                return Err(format!("Cannot extend sealed or predefined table via dotted key at line {}", i + 1));
            }
            dotted_tables.insert(full);
        }

        let val = parse_toml_value(toml_trim(&val_buf))?;
        if matches!(val, Value::Object(_) | Value::Array(_)) {
            let mut full = current_path.clone();
            full.extend(key_parts.iter().cloned());
            sealed_paths.insert(full);
        }
        insert_toml_value(&mut root, &current_path, current_is_array, &key_parts, val)?;
        i += 1;
    }

    Ok(Value::Object(root))
}

fn toml_has_unclosed_multiline_string(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut idx = 0;
    let mut mode: Option<&'static [u8]> = None; // Some(b"\"\"\"") or Some(b"'''")
    let mut in_dq = false;
    let mut in_sq = false;
    let mut escaped = false;
    while idx < bytes.len() {
        if let Some(delim) = mode {
            if delim == b"\"\"\"" && bytes[idx] == b'\\' {
                idx += 2;
                continue;
            }
            if bytes[idx..].starts_with(delim) {
                // Handle up to 2 extra quotes before closing (e.g. """foo""""")
                idx += delim.len();
                while idx < bytes.len() && bytes[idx] == delim[0] {
                    idx += 1;
                }
                mode = None;
                continue;
            }
            idx += 1;
            continue;
        }
        if escaped {
            escaped = false;
            idx += 1;
            continue;
        }
        if in_dq {
            if bytes[idx] == b'\\' {
                escaped = true;
            } else if bytes[idx] == b'"' {
                in_dq = false;
            }
            idx += 1;
            continue;
        }
        if in_sq {
            if bytes[idx] == b'\'' {
                in_sq = false;
            }
            idx += 1;
            continue;
        }
        if bytes[idx..].starts_with(b"\"\"\"") {
            mode = Some(b"\"\"\"");
            idx += 3;
            continue;
        }
        if bytes[idx..].starts_with(b"'''") {
            mode = Some(b"'''");
            idx += 3;
            continue;
        }
        match bytes[idx] {
            b'"' => in_dq = true,
            b'\'' => in_sq = true,
            b'#' => break,
            _ => {}
        }
        idx += 1;
    }
    mode.is_some()
}

fn strip_toml_comment_multiline(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut idx = 0;
    let mut mode: Option<&'static [u8]> = None;
    let mut in_dq = false;
    let mut in_sq = false;
    let mut escaped = false;
    while idx < bytes.len() {
        if let Some(delim) = mode {
            if delim == b"\"\"\"" && bytes[idx] == b'\\' {
                idx += 2;
                continue;
            }
            if bytes[idx..].starts_with(delim) {
                idx += delim.len();
                while idx < bytes.len() && bytes[idx] == delim[0] {
                    idx += 1;
                }
                mode = None;
                continue;
            }
            idx += 1;
            continue;
        }
        if escaped {
            escaped = false;
            idx += 1;
            continue;
        }
        if in_dq {
            if bytes[idx] == b'\\' {
                escaped = true;
            } else if bytes[idx] == b'"' {
                in_dq = false;
            }
            idx += 1;
            continue;
        }
        if in_sq {
            if bytes[idx] == b'\'' {
                in_sq = false;
            }
            idx += 1;
            continue;
        }
        if bytes[idx..].starts_with(b"\"\"\"") {
            mode = Some(b"\"\"\"");
            idx += 3;
            continue;
        }
        if bytes[idx..].starts_with(b"'''") {
            mode = Some(b"'''");
            idx += 3;
            continue;
        }
        match bytes[idx] {
            b'"' => in_dq = true,
            b'\'' => in_sq = true,
            b'#' => return &s[..idx],
            _ => {}
        }
        idx += 1;
    }
    s
}

fn strip_toml_comment(line: &str) -> &str {
    strip_toml_comment_multiline(line)
}

fn split_toml_kv(line: &str) -> Option<(&str, &str)> {
    let mut in_dq = false;
    let mut in_sq = false;
    let mut escaped = false;
    for (idx, b) in line.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' if in_dq => escaped = true,
            b'"' if !in_sq => in_dq = !in_dq,
            b'\'' if !in_dq => in_sq = !in_sq,
            b'=' if !in_dq && !in_sq => return Some((line[..idx].trim(), line[idx + 1..].trim())),
            _ => {}
        }
    }
    None
}

fn toml_brackets_balanced(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut idx = 0;
    let mut depth = 0i32;
    let mut mode: Option<&'static [u8]> = None;
    let mut in_dq = false;
    let mut in_sq = false;
    let mut escaped = false;
    while idx < bytes.len() {
        if let Some(delim) = mode {
            if delim == b"\"\"\"" && bytes[idx] == b'\\' {
                idx += 2;
                continue;
            }
            if bytes[idx..].starts_with(delim) {
                idx += delim.len();
                while idx < bytes.len() && bytes[idx] == delim[0] {
                    idx += 1;
                }
                mode = None;
                continue;
            }
            idx += 1;
            continue;
        }
        if escaped {
            escaped = false;
            idx += 1;
            continue;
        }
        if in_dq {
            if bytes[idx] == b'\\' {
                escaped = true;
            } else if bytes[idx] == b'"' {
                in_dq = false;
            }
            idx += 1;
            continue;
        }
        if in_sq {
            if bytes[idx] == b'\'' {
                in_sq = false;
            }
            idx += 1;
            continue;
        }
        if bytes[idx..].starts_with(b"\"\"\"") {
            mode = Some(b"\"\"\"");
            idx += 3;
            continue;
        }
        if bytes[idx..].starts_with(b"'''") {
            mode = Some(b"'''");
            idx += 3;
            continue;
        }
        match bytes[idx] {
            b'"' => in_dq = true,
            b'\'' => in_sq = true,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
        idx += 1;
    }
    depth == 0 && mode.is_none() && !in_dq && !in_sq && !escaped
}

fn parse_toml_key_segment(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("Empty TOML key segment".into());
    }
    if (t.starts_with('"') && t.ends_with('"') && t.len() >= 2)
        || (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2)
    {
        if t.starts_with("\"\"\"") || t.starts_with("'''") {
            return Err("Multiline string cannot be used as TOML key".into());
        }
        return parse_toml_string_literal(t, false);
    }
    if t.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(t.to_string())
    } else {
        Err(format!("Invalid bare TOML key: {t}"))
    }
}

fn split_toml_key_path(raw: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_dq = false;
    let mut in_sq = false;
    let mut escaped = false;
    for ch in raw.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_dq => {
                cur.push(ch);
                escaped = true;
            }
            '"' if !in_sq => {
                in_dq = !in_dq;
                cur.push(ch);
            }
            '\'' if !in_dq => {
                in_sq = !in_sq;
                cur.push(ch);
            }
            '.' if !in_dq && !in_sq => {
                parts.push(parse_toml_key_segment(&cur)?);
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    if in_dq || in_sq || escaped {
        return Err("Unclosed quote in TOML key".into());
    }
    parts.push(parse_toml_key_segment(&cur)?);
    Ok(parts)
}

fn parse_toml_string_literal(s: &str, allow_multiline: bool) -> Result<String, String> {
    if let Some(after_open) = s.strip_prefix("\"\"\"") {
        if !allow_multiline {
            return Err("Multiline string not allowed here".into());
        }
        let mut trailing_quotes = after_open.bytes().rev().take_while(|&b| b == b'"').count();
        if trailing_quotes > 3 {
            let first_quote_idx = after_open.len() - trailing_quotes;
            let backslashes = after_open[..first_quote_idx]
                .bytes()
                .rev()
                .take_while(|&b| b == b'\\')
                .count();
            if backslashes % 2 == 1 {
                trailing_quotes -= 1;
            }
        }
        if trailing_quotes < 3 || trailing_quotes > 5 || after_open.len() < trailing_quotes {
            return Err("Invalid multiline basic string closing quotes".into());
        }
        let inner = &after_open[..after_open.len() - 3];
        // Ensure no unescaped `"""` appears inside inner (except up to 2 trailing quotes)
        let body_no_trailing = &after_open[..after_open.len() - trailing_quotes];
        if has_unescaped_triple(body_no_trailing, b'"') {
            return Err("Unescaped triple quote in multiline basic string".into());
        }
        let inner = inner.strip_prefix("\r\n").or_else(|| inner.strip_prefix('\n')).unwrap_or(inner);
        return unescape_toml_basic(inner, true);
    }
    if let Some(after_open) = s.strip_prefix("'''") {
        if !allow_multiline {
            return Err("Multiline string not allowed here".into());
        }
        let trailing_quotes = after_open.bytes().rev().take_while(|&b| b == b'\'').count();
        if trailing_quotes < 3 || trailing_quotes > 5 || after_open.len() < trailing_quotes {
            return Err("Invalid multiline literal string closing quotes".into());
        }
        let inner = &after_open[..after_open.len() - 3];
        let body_no_trailing = &after_open[..after_open.len() - trailing_quotes];
        if body_no_trailing.contains("'''") {
            return Err("Unescaped triple apostrophe in multiline literal string".into());
        }
        let inner = inner.strip_prefix("\r\n").or_else(|| inner.strip_prefix('\n')).unwrap_or(inner);
        return Ok(inner.to_string());
    }
    if let Some(inner) = s.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        if inner.contains('\n') || inner.contains('\r') {
            return Err("Newline in single-line basic string".into());
        }
        // Reject unescaped '"' inside single-line basic string (e.g. "a" "b")
        let mut esc = false;
        for b in inner.bytes() {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                return Err("Unescaped quote in single-line basic string".into());
            }
        }
        if esc {
            return Err("Trailing backslash in basic string".into());
        }
        return unescape_toml_basic(inner, false);
    }
    if let Some(inner) = s.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        if inner.contains('\n') || inner.contains('\r') || inner.contains('\'') {
            return Err("Invalid single-line literal string".into());
        }
        return Ok(inner.to_string());
    }
    Err("Invalid TOML string literal".into())
}

fn has_unescaped_triple(s: &str, quote: u8) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut esc = false;
    while i < bytes.len() {
        if esc {
            esc = false;
            i += 1;
            continue;
        }
        if bytes[i] == b'\\' {
            esc = true;
            i += 1;
            continue;
        }
        if bytes[i] == quote && bytes.get(i + 1) == Some(&quote) && bytes.get(i + 2) == Some(&quote) {
            return true;
        }
        i += 1;
    }
    false
}

fn unescape_toml_basic(inner: &str, multiline: bool) -> Result<String, String> {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let Some(esc) = chars.next() else {
            return Err("Trailing backslash in TOML string".into());
        };
        match esc {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            'b' => out.push('\u{0008}'),
            'f' => out.push('\u{000C}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'e' => out.push('\u{001B}'),
            'x' => {
                let hex: String = chars.by_ref().take(2).collect();
                if hex.len() != 2 {
                    return Err("Incomplete \\x escape".into());
                }
                let code = u8::from_str_radix(&hex, 16).map_err(|_| "Invalid \\x escape")?;
                out.push(code as char);
            }
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                if hex.len() != 4 {
                    return Err("Incomplete \\u escape".into());
                }
                let code = u32::from_str_radix(&hex, 16).map_err(|_| "Invalid \\u escape")?;
                let c = char::from_u32(code).ok_or("Invalid Unicode scalar in \\u")?;
                out.push(c);
            }
            'U' => {
                let hex: String = chars.by_ref().take(8).collect();
                if hex.len() != 8 {
                    return Err("Incomplete \\U escape".into());
                }
                let code = u32::from_str_radix(&hex, 16).map_err(|_| "Invalid \\U escape")?;
                let c = char::from_u32(code).ok_or("Invalid Unicode scalar in \\U")?;
                out.push(c);
            }
            ' ' | '\t' | '\r' | '\n' if multiline => {
                // Line-ending backslash trims whitespace including newlines
                let mut saw_nl = matches!(esc, '\r' | '\n');
                while let Some(&next) = chars.peek() {
                    if matches!(next, ' ' | '\t' | '\r' | '\n') {
                        if matches!(next, '\r' | '\n') {
                            saw_nl = true;
                        }
                        chars.next();
                    } else {
                        break;
                    }
                }
                if !saw_nl {
                    return Err("Invalid backslash-whitespace escape in multiline string".into());
                }
            }
            _ => return Err(format!("Invalid escape \\{esc} in TOML string")),
        }
    }
    Ok(out)
}

fn valid_toml_underscores(s: &str, radix_prefix: bool) -> bool {
    let body = if radix_prefix { &s[2..] } else { s };
    if body.is_empty() || body.starts_with('_') || body.ends_with('_') || body.contains("__") {
        return false;
    }
    !s.contains("._") && !s.contains("_.") && !s.contains("+_") && !s.contains("-_") && !s.contains("_e") && !s.contains("e_") && !s.contains("_E") && !s.contains("E_")
}

fn is_toml_datetime_like(s: &str) -> bool {
    let bytes = s.as_bytes();
    let parse_u8 = |b: &[u8]| -> Option<u8> {
        if b.len() == 2 && b[0].is_ascii_digit() && b[1].is_ascii_digit() {
            Some((b[0] - b'0') * 10 + (b[1] - b'0'))
        } else {
            None
        }
    };
    let parse_date = |b: &[u8]| -> Option<usize> {
        if b.len() < 10
            || !b[0..4].iter().all(u8::is_ascii_digit)
            || b[4] != b'-'
            || b[7] != b'-'
        {
            return None;
        }
        let year = std::str::from_utf8(&b[0..4]).ok()?.parse::<u32>().ok()?;
        let month = parse_u8(&b[5..7])?;
        let day = parse_u8(&b[8..10])?;
        let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
        let max_day = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        if (1..=max_day).contains(&day) {
            Some(10)
        } else {
            None
        }
    };
    let parse_time = |b: &[u8]| -> Option<usize> {
        if b.len() < 5 || b[2] != b':' {
            return None;
        }
        let hour = parse_u8(&b[0..2])?;
        let min = parse_u8(&b[3..5])?;
        if hour > 23 || min > 59 {
            return None;
        }
        let mut pos = 5;
        if b.get(pos) == Some(&b':') {
            if b.len() < pos + 3 {
                return None;
            }
            let sec = parse_u8(&b[pos + 1..pos + 3])?;
            if sec > 60 {
                return None;
            }
            pos += 3;
            if b.get(pos) == Some(&b'.') {
                pos += 1;
                let frac_start = pos;
                while pos < b.len() && b[pos].is_ascii_digit() {
                    pos += 1;
                }
                if pos == frac_start {
                    return None;
                }
            }
        }
        Some(pos)
    };
    let parse_offset = |b: &[u8]| -> Option<usize> {
        if matches!(b.first(), Some(b'Z' | b'z')) {
            return Some(1);
        }
        if matches!(b.first(), Some(b'+' | b'-')) && b.len() >= 6 && b[3] == b':' {
            let hh = parse_u8(&b[1..3])?;
            let mm = parse_u8(&b[4..6])?;
            if hh <= 23 && mm <= 59 {
                return Some(6);
            }
        }
        None
    };

    if let Some(d_len) = parse_date(bytes) {
        if d_len == bytes.len() {
            return true;
        }
        if !matches!(bytes[d_len], b'T' | b't' | b' ') {
            return false;
        }
        let rest = &bytes[d_len + 1..];
        let Some(t_len) = parse_time(rest) else {
            return false;
        };
        if t_len == rest.len() {
            return true;
        }
        return parse_offset(&rest[t_len..]) == Some(rest.len() - t_len);
    }
    parse_time(bytes) == Some(bytes.len())
}

fn parse_toml_value(s: &str) -> Result<Value, String> {
    if s.is_empty() {
        return Err("Empty TOML value".into());
    }
    if s == "true" {
        return Ok(Value::Bool(true));
    }
    if s == "false" {
        return Ok(Value::Bool(false));
    }
    if s.starts_with('"') || s.starts_with('\'') {
        return Ok(Value::String(parse_toml_string_literal(s, true)?));
    }
    if s.starts_with('[') && s.ends_with(']') {
        let inner = s[1..s.len() - 1].trim();
        if inner.is_empty() {
            return Ok(Value::Array(Vec::new()));
        }
        let parts = split_top_level_commas(inner);
        let mut items = Vec::with_capacity(parts.len());
        for (idx, part) in parts.iter().enumerate() {
            if part.is_empty() {
                if idx + 1 == parts.len() {
                    // Single trailing comma allowed in TOML arrays
                    break;
                }
                return Err("Empty element in TOML array".into());
            }
            items.push(parse_toml_value(part)?);
        }
        return Ok(Value::Array(items));
    }
    if s.starts_with('{') && s.ends_with('}') {
        let inner = s[1..s.len() - 1].trim();
        let mut map = Map::new();
        if inner.is_empty() {
            return Ok(Value::Object(map));
        }
        let parts = split_top_level_commas(inner);
        let mut inline_sealed: std::collections::HashSet<Vec<String>> = std::collections::HashSet::new();
        for (idx, item) in parts.iter().enumerate() {
            if item.is_empty() {
                if idx + 1 == parts.len() && idx > 0 {
                    // Single trailing comma allowed in TOML 1.1 inline tables
                    break;
                }
                return Err("Empty entry in TOML inline table".into());
            }
            let Some((k, v)) = split_toml_kv(item) else {
                return Err("Invalid entry in TOML inline table".into());
            };
            let key_parts = split_toml_key_path(k)?;
            if (1..key_parts.len()).any(|p| inline_sealed.contains(&key_parts[..p])) {
                return Err("Cannot extend inline table or array via dotted key".into());
            }
            let parsed_v = parse_toml_value(v)?;
            if matches!(parsed_v, Value::Object(_) | Value::Array(_)) {
                inline_sealed.insert(key_parts.clone());
            }
            insert_toml_value(&mut map, &[], false, &key_parts, parsed_v)?;
        }
        return Ok(Value::Object(map));
    }
    if matches!(s, "inf" | "+inf" | "-inf" | "nan" | "+nan" | "-nan") {
        return Ok(Value::String(s.to_string()));
    }
    if let Some(hex) = s.strip_prefix("0x") {
        if !valid_toml_underscores(s, true) || !hex.as_bytes().first().is_some_and(u8::is_ascii_hexdigit) {
            return Err("Invalid hex integer".into());
        }
        let n = i64::from_str_radix(&hex.replace('_', ""), 16)
            .map_err(|_| format!("Invalid hex integer: {s}"))?;
        return Ok(Value::Number(n.into()));
    }
    if let Some(oct) = s.strip_prefix("0o") {
        if !valid_toml_underscores(s, true) || !oct.as_bytes().first().is_some_and(|b| matches!(b, b'0'..=b'7')) {
            return Err("Invalid octal integer".into());
        }
        let n = i64::from_str_radix(&oct.replace('_', ""), 8)
            .map_err(|_| format!("Invalid octal integer: {s}"))?;
        return Ok(Value::Number(n.into()));
    }
    if let Some(bin) = s.strip_prefix("0b") {
        if !valid_toml_underscores(s, true) || !bin.as_bytes().first().is_some_and(|b| matches!(b, b'0' | b'1')) {
            return Err("Invalid binary integer".into());
        }
        let n = i64::from_str_radix(&bin.replace('_', ""), 2)
            .map_err(|_| format!("Invalid binary integer: {s}"))?;
        return Ok(Value::Number(n.into()));
    }
    if is_toml_datetime_like(s) {
        return Ok(Value::String(s.to_string()));
    }
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    if !unsigned.is_empty() && unsigned.as_bytes()[0].is_ascii_digit() {
        if !valid_toml_underscores(s, false) {
            return Err(format!("Invalid underscores in TOML number: {s}"));
        }
        let no_underscore = s.replace('_', "");
        if !no_underscore.contains(['.', 'e', 'E']) {
            let u_clean = unsigned.replace('_', "");
            if u_clean.len() > 1 && u_clean.starts_with('0') {
                return Err(format!("Leading zero in TOML integer: {s}"));
            }
            if let Ok(n) = no_underscore.parse::<i64>() {
                return Ok(Value::Number(n.into()));
            }
        } else {
            // Check float rules: no leading zero before integer part >1 digit, digits on both sides of '.'
            let mantissa = no_underscore.split(['e', 'E']).next().unwrap_or("");
            let mantissa_u = mantissa.strip_prefix(['+', '-']).unwrap_or(mantissa);
            if let Some((int_part, frac_part)) = mantissa_u.split_once('.') {
                if int_part.is_empty() || frac_part.is_empty() || (int_part.len() > 1 && int_part.starts_with('0')) {
                    return Err(format!("Invalid TOML float: {s}"));
                }
            } else if mantissa_u.len() > 1 && mantissa_u.starts_with('0') {
                return Err(format!("Invalid TOML float: {s}"));
            }
            if let Ok(f) = no_underscore.parse::<f64>()
                && let Some(num) = serde_json::Number::from_f64(f)
            {
                return Ok(Value::Number(num));
            }
        }
    }
    Err(format!("Invalid TOML value: {s}"))
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut idx = 0;
    let mut depth = 0i32;
    let mut mode: Option<&'static [u8]> = None;
    let mut in_dq = false;
    let mut in_sq = false;
    let mut escaped = false;
    while idx < bytes.len() {
        if let Some(delim) = mode {
            if delim == b"\"\"\"" && bytes[idx] == b'\\' {
                idx += 2;
                continue;
            }
            if bytes[idx..].starts_with(delim) {
                idx += delim.len();
                while idx < bytes.len() && bytes[idx] == delim[0] {
                    idx += 1;
                }
                mode = None;
                continue;
            }
            idx += 1;
            continue;
        }
        if escaped {
            escaped = false;
            idx += 1;
            continue;
        }
        if in_dq {
            if bytes[idx] == b'\\' {
                escaped = true;
            } else if bytes[idx] == b'"' {
                in_dq = false;
            }
            idx += 1;
            continue;
        }
        if in_sq {
            if bytes[idx] == b'\'' {
                in_sq = false;
            }
            idx += 1;
            continue;
        }
        if bytes[idx..].starts_with(b"\"\"\"") {
            mode = Some(b"\"\"\"");
            idx += 3;
            continue;
        }
        if bytes[idx..].starts_with(b"'''") {
            mode = Some(b"'''");
            idx += 3;
            continue;
        }
        match bytes[idx] {
            b'"' => in_dq = true,
            b'\'' => in_sq = true,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth -= 1,
            b',' if depth == 0 => {
                parts.push(s[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
        idx += 1;
    }
    parts.push(s[start..].trim());
    parts
}

fn ensure_toml_table<'a>(
    root: &'a mut Map<String, Value>,
    path: &[String],
) -> Result<&'a mut Map<String, Value>, String> {
    let mut cur = root;
    for seg in path {
        let entry = cur
            .entry(seg.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        if entry.is_array() {
            let Some(last) = entry.as_array_mut().and_then(|a| a.last_mut()) else {
                return Err(format!("Empty TOML array of tables at '{seg}'"));
            };
            cur = last
                .as_object_mut()
                .ok_or_else(|| format!("TOML path '{seg}' is not a table"))?;
        } else {
            cur = entry
                .as_object_mut()
                .ok_or_else(|| format!("TOML path '{seg}' is already a non-table value"))?;
        }
    }
    Ok(cur)
}

fn ensure_toml_table_array_item(root: &mut Map<String, Value>, path: &[String]) -> Result<(), String> {
    if path.is_empty() {
        return Err("Empty TOML array-of-tables path".into());
    }
    let parent = ensure_toml_table(root, &path[..path.len() - 1])?;
    let key = path.last().unwrap();
    let arr = parent
        .entry(key.clone())
        .or_insert_with(|| Value::Array(Vec::new()));
    let arr_mut = arr
        .as_array_mut()
        .ok_or_else(|| format!("TOML key '{key}' is not an array of tables"))?;
    arr_mut.push(Value::Object(Map::new()));
    Ok(())
}

fn insert_toml_value(
    root: &mut Map<String, Value>,
    table_path: &[String],
    is_array: bool,
    key_parts: &[String],
    val: Value,
) -> Result<(), String> {
    let target = if is_array && !table_path.is_empty() {
        let parent = ensure_toml_table(root, &table_path[..table_path.len() - 1])?;
        parent
            .get_mut(table_path.last().unwrap())
            .and_then(Value::as_array_mut)
            .and_then(|a| a.last_mut())
            .and_then(Value::as_object_mut)
            .ok_or_else(|| "Missing TOML array table item".to_string())?
    } else {
        ensure_toml_table(root, table_path)?
    };
    let leaf_parent = if key_parts.len() > 1 {
        ensure_toml_table(target, &key_parts[..key_parts.len() - 1])?
    } else {
        target
    };
    if let Some(k) = key_parts.last() {
        if leaf_parent.contains_key(k) {
            return Err(format!("Duplicate TOML key '{k}'"));
        }
        leaf_parent.insert(k.clone(), val);
    }
    Ok(())
}

// ============================================================================
// 3. JSON Schema & OpenAPI Specification Detection
// ============================================================================

pub(super) fn try_build_schema_or_openapi_blocks(
    val: &Value,
    byte_size: usize,
    fields: &[Field],
) -> Option<(PreviewSummary, Vec<PreviewBlock>)> {
    let Value::Object(map) = val else {
        return None;
    };
    if (map.contains_key("openapi") || map.contains_key("swagger"))
        && (map.get("paths").is_some_and(Value::is_object)
            || map.get("components").is_some_and(Value::is_object))
    {
        return Some(build_openapi_preview(map, byte_size, fields.len()));
    }
    if map.contains_key("$schema")
        || (map.get("properties").is_some_and(Value::is_object)
            && (map.contains_key("type") || map.contains_key("title") || map.contains_key("required")))
    {
        return Some(build_json_schema_preview(map, byte_size, fields.len()));
    }
    None
}

pub(crate) fn build_json_schema_preview(
    map: &Map<String, Value>,
    byte_size: usize,
    field_count: usize,
) -> (PreviewSummary, Vec<PreviewBlock>) {
    let mut blocks = Vec::new();
    let title = map
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("JSON Schema");
    let mut meta_rows = vec![vec![
        TableCellValue {
            text: "Title".into(),
            kind: ValueKind::Attribute,
        },
        TableCellValue {
            text: title.into(),
            kind: ValueKind::String,
        },
    ]];
    for key in ["$schema", "$id", "type", "description"] {
        if let Some(v) = map.get(key).and_then(Value::as_str) {
            meta_rows.push(vec![
                TableCellValue {
                    text: key.into(),
                    kind: ValueKind::Attribute,
                },
                TableCellValue {
                    text: v.into(),
                    kind: ValueKind::String,
                },
            ]);
        }
    }
    blocks.push(PreviewBlock::Table {
        title: Some("Schema Overview".into()),
        depth: 0,
        headers: vec!["Field".into(), "Value".into()],
        rows: meta_rows,
    });

    if let Some(props) = map.get("properties").and_then(Value::as_object) {
        blocks.push(schema_properties_table(
            "Properties",
            props,
            map.get("required").and_then(Value::as_array),
        ));
    }
    if let Some(defs) = map
        .get("$defs")
        .or_else(|| map.get("definitions"))
        .and_then(Value::as_object)
    {
        for (dname, dval) in defs.iter().take(20) {
            if let Some(props) = dval.get("properties").and_then(Value::as_object) {
                blocks.push(schema_properties_table(
                    &format!("Definition: {dname}"),
                    props,
                    dval.get("required").and_then(Value::as_array),
                ));
            }
        }
    }

    let summary = summarize_blocks(
        byte_size,
        field_count,
        &blocks,
        Some("JSON Schema".into()),
        Vec::new(),
    );
    (summary, blocks)
}

fn schema_properties_table(
    title: &str,
    props: &Map<String, Value>,
    required_arr: Option<&Vec<Value>>,
) -> PreviewBlock {
    let required: BTreeSet<&str> = required_arr
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let rows: Vec<Vec<TableCellValue>> = props
        .iter()
        .map(|(k, v)| {
            let ty = v
                .get("type")
                .map(|t| match t {
                    Value::String(s) => s.clone(),
                    _ => t.to_string(),
                })
                .or_else(|| {
                    v.get("$ref")
                        .and_then(Value::as_str)
                        .map(|r| format!("$ref: {r}"))
                })
                .unwrap_or_else(|| "any".into());
            let req = required.contains(k.as_str());
            let constraints = v
                .get("enum")
                .map(|e| format!("enum: {e}"))
                .or_else(|| v.get("format").and_then(Value::as_str).map(|f| format!("format: {f}")))
                .or_else(|| v.get("default").map(|d| format!("default: {d}")))
                .unwrap_or_default();
            let desc = v
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            vec![
                TableCellValue {
                    text: k.clone(),
                    kind: ValueKind::Attribute,
                },
                TableCellValue {
                    text: ty,
                    kind: ValueKind::Number,
                },
                TableCellValue {
                    text: if req { "required" } else { "optional" }.into(),
                    kind: if req {
                        ValueKind::Boolean
                    } else {
                        ValueKind::Null
                    },
                },
                TableCellValue {
                    text: constraints,
                    kind: ValueKind::String,
                },
                TableCellValue {
                    text: desc,
                    kind: ValueKind::String,
                },
            ]
        })
        .collect();
    PreviewBlock::Table {
        title: Some(format!("{title} ({} fields)", rows.len())),
        depth: 0,
        headers: vec![
            "Property".into(),
            "Type".into(),
            "Required".into(),
            "Constraints".into(),
            "Description".into(),
        ],
        rows,
    }
}

pub(crate) fn build_openapi_preview(
    map: &Map<String, Value>,
    byte_size: usize,
    field_count: usize,
) -> (PreviewSummary, Vec<PreviewBlock>) {
    let mut blocks = Vec::new();
    let info = map.get("info").and_then(Value::as_object);
    let title = info
        .and_then(|i| i.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("OpenAPI Specification");
    let version = info
        .and_then(|i| i.get("version"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let spec_ver = map
        .get("openapi")
        .or_else(|| map.get("swagger"))
        .and_then(Value::as_str)
        .unwrap_or("");
    blocks.push(PreviewBlock::Table {
        title: Some("API Info".into()),
        depth: 0,
        headers: vec!["Field".into(), "Value".into()],
        rows: vec![
            vec![
                TableCellValue {
                    text: "Title".into(),
                    kind: ValueKind::Attribute,
                },
                TableCellValue {
                    text: title.into(),
                    kind: ValueKind::String,
                },
            ],
            vec![
                TableCellValue {
                    text: "API / Spec Version".into(),
                    kind: ValueKind::Attribute,
                },
                TableCellValue {
                    text: format!("{version} (OpenAPI {spec_ver})"),
                    kind: ValueKind::String,
                },
            ],
        ],
    });

    if let Some(paths) = map.get("paths").and_then(Value::as_object) {
        let mut ep_rows = Vec::new();
        for (path, methods) in paths {
            let Some(m_obj) = methods.as_object() else { continue };
            for (method, op) in m_obj {
                let m_lower = method.to_ascii_lowercase();
                if !matches!(
                    m_lower.as_str(),
                    "get" | "post" | "put" | "patch" | "delete" | "head" | "options"
                ) {
                    continue;
                }
                let summary = op
                    .get("summary")
                    .or_else(|| op.get("operationId"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let resps: Vec<String> = op
                    .get("responses")
                    .and_then(Value::as_object)
                    .map(|r| r.keys().cloned().collect())
                    .unwrap_or_default();
                ep_rows.push(vec![
                    TableCellValue {
                        text: method.to_ascii_uppercase(),
                        kind: ValueKind::Boolean,
                    },
                    TableCellValue {
                        text: path.clone(),
                        kind: ValueKind::Attribute,
                    },
                    TableCellValue {
                        text: summary,
                        kind: ValueKind::String,
                    },
                    TableCellValue {
                        text: resps.join(", "),
                        kind: ValueKind::Number,
                    },
                ]);
            }
        }
        if !ep_rows.is_empty() {
            blocks.push(PreviewBlock::Table {
                title: Some(format!("Endpoints ({})", ep_rows.len())),
                depth: 0,
                headers: vec![
                    "Method".into(),
                    "Path".into(),
                    "Summary".into(),
                    "Responses".into(),
                ],
                rows: ep_rows,
            });
        }
    }

    if let Some(schemas) = map
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(Value::as_object)
    {
        for (sname, sval) in schemas.iter().take(20) {
            if let Some(props) = sval.get("properties").and_then(Value::as_object) {
                blocks.push(schema_properties_table(
                    &format!("Schema: {sname}"),
                    props,
                    sval.get("required").and_then(Value::as_array),
                ));
            }
        }
    }

    let summary = summarize_blocks(
        byte_size,
        field_count,
        &blocks,
        Some(format!("OpenAPI ({title})")),
        Vec::new(),
    );
    (summary, blocks)
}

#[allow(dead_code)]
fn _keep_json_fields() {
    let _ = json_fields;
}
