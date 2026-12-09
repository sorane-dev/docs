// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Reproducible Data Reports (Quarto / R Markdown style) for soraneDocs.
//!
//! Evaluates ```` ```sql source="./data.csv" render="table|chart" ```` fences
//! against CSV / TSV / JSONL / preloaded tables (pure-Rust, WASM-safe) and
//! expands them into native GFM tables or ```` ```chart ```` blocks ready for
//! DOCX / PPTX export.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone)]
pub struct TabularData {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReproducibleReportResult {
    pub markdown: String,
    pub queries_executed: usize,
    pub tables_rendered: usize,
    pub charts_rendered: usize,
    pub warnings: Vec<String>,
}

fn parse_csv_line(line: &str, delim: char) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == delim {
            fields.push(cur.trim().to_owned());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    fields.push(cur.trim().to_owned());
    fields
}

pub fn parse_delimited_table(text: &str, delim: char) -> Option<TabularData> {
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty());
    let header_line = lines.next()?;
    let headers = parse_csv_line(header_line, delim);
    if headers.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for l in lines {
        let mut r = parse_csv_line(l, delim);
        r.resize(headers.len(), String::new());
        rows.push(r);
    }
    Some(TabularData { headers, rows })
}

pub fn parse_jsonl_table(text: &str) -> Option<TabularData> {
    let mut headers: Vec<String> = Vec::new();
    let mut objects: Vec<serde_json::Map<String, serde_json::Value>> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str(line) {
            for k in map.keys() {
                if !headers.contains(k) {
                    headers.push(k.clone());
                }
            }
            objects.push(map);
        }
    }
    if headers.is_empty() {
        return None;
    }
    let rows = objects
        .into_iter()
        .map(|obj| {
            headers
                .iter()
                .map(|h| match obj.get(h) {
                    Some(serde_json::Value::String(s)) => s.clone(),
                    Some(serde_json::Value::Null) | None => String::new(),
                    Some(other) => other.to_string(),
                })
                .collect()
        })
        .collect();
    Some(TabularData { headers, rows })
}

fn parse_fence_attrs(info: &str) -> BTreeMap<String, String> {
    let mut attrs = BTreeMap::new();
    let bytes = info.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let kstart = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key = info[kstart..i].trim().to_ascii_lowercase();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            let val = if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let v = info[vstart..i].to_owned();
                if i < bytes.len() {
                    i += 1;
                }
                v
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                info[vstart..i].to_owned()
            };
            attrs.insert(key, val);
        }
    }
    attrs
}

fn col_index(headers: &[String], name: &str) -> Option<usize> {
    let clean = name.trim().trim_matches('"').trim_matches('`');
    headers
        .iter()
        .position(|h| h.eq_ignore_ascii_case(clean))
}

fn parse_f64(s: &str) -> Option<f64> {
    s.trim().replace(',', "").parse::<f64>().ok()
}

fn format_num(v: f64) -> String {
    if (v.fract()).abs() < 1e-9 {
        format!("{:.0}", v)
    } else {
        format!("{:.2}", v)
    }
}

/// Lightweight, WASM-safe SQL evaluator supporting:
/// `SELECT <cols | SUM(c) | AVG(c) | COUNT(*)> [FROM ...] [WHERE col = 'val' | col > N] [GROUP BY col] [ORDER BY col [ASC|DESC]] [LIMIT N]`
pub fn execute_simple_sql(table: &TabularData, sql: &str) -> Result<TabularData, String> {
    let flat = sql
        .lines()
        .map(|l| l.split("--").next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(';')
        .trim()
        .to_owned();

    let upper = flat.to_ascii_uppercase();
    if !upper.starts_with("SELECT ") {
        return Err("SQL must start with SELECT".to_owned());
    }

    let find_kw = |kw: &str| -> Option<usize> { upper.find(kw) };
    let from_pos = find_kw(" FROM ");
    let where_pos = find_kw(" WHERE ");
    let group_pos = find_kw(" GROUP BY ");
    let order_pos = find_kw(" ORDER BY ");
    let limit_pos = find_kw(" LIMIT ");

    let select_end = [from_pos, where_pos, group_pos, order_pos, limit_pos]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(flat.len());
    let select_clause = flat[7..select_end].trim();

    // 1. WHERE filter
    let mut filtered: Vec<&Vec<String>> = table.rows.iter().collect();
    if let Some(wp) = where_pos {
        let wend = [group_pos, order_pos, limit_pos]
            .into_iter()
            .flatten()
            .filter(|&p| p > wp)
            .min()
            .unwrap_or(flat.len());
        let cond = flat[wp + 7..wend].trim();
        for op in [">=", "<=", "!=", "<>", "=", ">", "<"] {
            if let Some((lhs, rhs)) = cond.split_once(op) {
                if let Some(ci) = col_index(&table.headers, lhs) {
                    let rhs_clean = rhs.trim().trim_matches('\'').trim_matches('"');
                    let rhs_num = parse_f64(rhs_clean);
                    filtered.retain(|row| {
                        let cell = row.get(ci).map(String::as_str).unwrap_or("");
                        match op {
                            "=" => cell.eq_ignore_ascii_case(rhs_clean),
                            "!=" | "<>" => !cell.eq_ignore_ascii_case(rhs_clean),
                            ">" => parse_f64(cell).zip(rhs_num).is_some_and(|(a, b)| a > b),
                            ">=" => parse_f64(cell).zip(rhs_num).is_some_and(|(a, b)| a >= b),
                            "<" => parse_f64(cell).zip(rhs_num).is_some_and(|(a, b)| a < b),
                            "<=" => parse_f64(cell).zip(rhs_num).is_some_and(|(a, b)| a <= b),
                            _ => true,
                        }
                    });
                }
                break;
            }
        }
    }

    let select_items: Vec<&str> = select_clause.split(',').map(str::trim).collect();
    let has_agg = select_items.iter().any(|s| {
        let u = s.to_ascii_uppercase();
        u.starts_with("SUM(") || u.starts_with("AVG(") || u.starts_with("COUNT(")
    });

    let mut out_headers: Vec<String> = Vec::new();
    let mut out_rows: Vec<Vec<String>> = Vec::new();

    if let Some(gp) = group_pos {
        let gend = [order_pos, limit_pos]
            .into_iter()
            .flatten()
            .filter(|&p| p > gp)
            .min()
            .unwrap_or(flat.len());
        let group_col = flat[gp + 10..gend].trim();
        let gci = col_index(&table.headers, group_col)
            .ok_or_else(|| format!("GROUP BY column '{group_col}' not found"))?;

        let mut groups: BTreeMap<String, Vec<&Vec<String>>> = BTreeMap::new();
        for r in filtered {
            let key = r.get(gci).cloned().unwrap_or_default();
            groups.entry(key).or_default().push(r);
        }

        for item in &select_items {
            let alias = item
                .split_once(" AS ")
                .or_else(|| item.split_once(" as "))
                .map(|(_, a)| a.trim().to_owned())
                .unwrap_or_else(|| (*item).to_owned());
            out_headers.push(alias);
        }

        for (gkey, grows) in groups {
            let mut row = Vec::with_capacity(select_items.len());
            for item in &select_items {
                let expr = item
                    .split_once(" AS ")
                    .or_else(|| item.split_once(" as "))
                    .map(|(e, _)| e.trim())
                    .unwrap_or(*item);
                let eu = expr.to_ascii_uppercase();
                if eu.starts_with("COUNT(") {
                    row.push(grows.len().to_string());
                } else if let Some(inner) = eu.strip_prefix("SUM(").and_then(|s| s.strip_suffix(')')) {
                    let ci = col_index(&table.headers, inner)
                        .ok_or_else(|| format!("SUM column '{inner}' not found"))?;
                    let sum: f64 = grows
                        .iter()
                        .filter_map(|r| r.get(ci).and_then(|v| parse_f64(v)))
                        .sum();
                    row.push(format_num(sum));
                } else if let Some(inner) = eu.strip_prefix("AVG(").and_then(|s| s.strip_suffix(')')) {
                    let ci = col_index(&table.headers, inner)
                        .ok_or_else(|| format!("AVG column '{inner}' not found"))?;
                    let vals: Vec<f64> = grows
                        .iter()
                        .filter_map(|r| r.get(ci).and_then(|v| parse_f64(v)))
                        .collect();
                    let avg = if vals.is_empty() {
                        0.0
                    } else {
                        vals.iter().sum::<f64>() / vals.len() as f64
                    };
                    row.push(format_num(avg));
                } else if expr.eq_ignore_ascii_case(group_col) {
                    row.push(gkey.clone());
                } else if let Some(ci) = col_index(&table.headers, expr) {
                    row.push(
                        grows
                            .first()
                            .and_then(|r| r.get(ci))
                            .cloned()
                            .unwrap_or_default(),
                    );
                } else {
                    row.push(String::new());
                }
            }
            out_rows.push(row);
        }
    } else if has_agg {
        let mut row = Vec::with_capacity(select_items.len());
        for item in &select_items {
            let (expr, alias) = item
                .split_once(" AS ")
                .or_else(|| item.split_once(" as "))
                .map(|(e, a)| (e.trim(), a.trim().to_owned()))
                .unwrap_or((*item, (*item).to_owned()));
            out_headers.push(alias);
            let eu = expr.to_ascii_uppercase();
            if eu.starts_with("COUNT(") {
                row.push(filtered.len().to_string());
            } else if let Some(inner) = eu.strip_prefix("SUM(").and_then(|s| s.strip_suffix(')')) {
                let ci = col_index(&table.headers, inner)
                    .ok_or_else(|| format!("SUM column '{inner}' not found"))?;
                let sum: f64 = filtered
                    .iter()
                    .filter_map(|r| r.get(ci).and_then(|v| parse_f64(v)))
                    .sum();
                row.push(format_num(sum));
            } else if let Some(inner) = eu.strip_prefix("AVG(").and_then(|s| s.strip_suffix(')')) {
                let ci = col_index(&table.headers, inner)
                    .ok_or_else(|| format!("AVG column '{inner}' not found"))?;
                let vals: Vec<f64> = filtered
                    .iter()
                    .filter_map(|r| r.get(ci).and_then(|v| parse_f64(v)))
                    .collect();
                let avg = if vals.is_empty() {
                    0.0
                } else {
                    vals.iter().sum::<f64>() / vals.len() as f64
                };
                row.push(format_num(avg));
            } else {
                row.push(String::new());
            }
        }
        out_rows.push(row);
    } else if select_clause == "*" {
        out_headers = table.headers.clone();
        out_rows = filtered.into_iter().cloned().collect();
    } else {
        let mut indices = Vec::new();
        for item in &select_items {
            let (expr, alias) = item
                .split_once(" AS ")
                .or_else(|| item.split_once(" as "))
                .map(|(e, a)| (e.trim(), a.trim().to_owned()))
                .unwrap_or((*item, (*item).to_owned()));
            let ci = col_index(&table.headers, expr)
                .ok_or_else(|| format!("SELECT column '{expr}' not found"))?;
            out_headers.push(alias);
            indices.push(ci);
        }
        for r in filtered {
            out_rows.push(
                indices
                    .iter()
                    .map(|&ci| r.get(ci).cloned().unwrap_or_default())
                    .collect(),
            );
        }
    }

    // 2. ORDER BY
    if let Some(op) = order_pos {
        let oend = limit_pos.filter(|&p| p > op).unwrap_or(flat.len());
        let spec = flat[op + 10..oend].trim();
        let mut parts = spec.split_whitespace();
        if let Some(col) = parts.next() {
            let desc = parts
                .next()
                .is_some_and(|d| d.eq_ignore_ascii_case("DESC"));
            if let Some(ci) = col_index(&out_headers, col) {
                out_rows.sort_by(|a, b| {
                    let av = a.get(ci).map(String::as_str).unwrap_or("");
                    let bv = b.get(ci).map(String::as_str).unwrap_or("");
                    let ord = match (parse_f64(av), parse_f64(bv)) {
                        (Some(x), Some(y)) => x.total_cmp(&y),
                        _ => av.cmp(bv),
                    };
                    if desc { ord.reverse() } else { ord }
                });
            }
        }
    }

    // 3. LIMIT
    if let Some(lp) = limit_pos {
        if let Ok(lim) = flat[lp + 7..].trim().parse::<usize>() {
            out_rows.truncate(lim);
        }
    }

    Ok(TabularData {
        headers: out_headers,
        rows: out_rows,
    })
}

fn render_gfm_table(t: &TabularData) -> String {
    if t.headers.is_empty() {
        return String::new();
    }
    let mut out = format!("| {} |\n", t.headers.join(" | "));
    out.push_str(&format!("| {} |\n", vec!["---"; t.headers.len()].join(" | ")));
    for r in &t.rows {
        let cells: Vec<String> = r.iter().map(|c| c.replace('|', "\\|")).collect();
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
    }
    out
}

fn render_chart_fence(t: &TabularData, chart_type: &str, title: Option<&str>) -> String {
    let mut out = String::from("```chart\n");
    out.push_str(&format!("type: {chart_type}\n"));
    if let Some(ti) = title {
        out.push_str(&format!("title: \"{}\"\n", ti.replace('"', "\\\"")));
    }
    out.push_str("data: |\n");
    out.push_str(&format!("  {}\n", t.headers.join(",")));
    for r in &t.rows {
        out.push_str(&format!("  {}\n", r.join(",")));
    }
    out.push_str("```\n");
    out
}

fn load_source_table(
    source: &str,
    base_dir: Option<&Path>,
    preloaded: &BTreeMap<String, TabularData>,
) -> Result<TabularData, String> {
    if let Some(t) = preloaded.get(source) {
        return Ok(t.clone());
    }
    let rel = source.trim_start_matches("./");
    if let Some(t) = preloaded.get(rel) {
        return Ok(t.clone());
    }
    let Some(dir) = base_dir else {
        return Err(format!("data source '{source}' not found (no base_dir)"));
    };
    let path = dir.join(source);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read data source '{}': {e}", path.display()))?;
    match ext.as_str() {
        "tsv" | "tab" => parse_delimited_table(&text, '\t')
            .ok_or_else(|| format!("empty TSV '{}'", path.display())),
        "jsonl" | "ndjson" => parse_jsonl_table(&text)
            .ok_or_else(|| format!("empty JSONL '{}'", path.display())),
        _ => parse_delimited_table(&text, ',')
            .ok_or_else(|| format!("empty CSV '{}'", path.display())),
    }
}

/// Expand ```` ```sql source="..." render="table|chart" ```` (or ```` ```data-query ... ````)
/// blocks in a Markdown manuscript into live GFM tables or native Office ```` ```chart ```` blocks.
pub fn render_reproducible_markdown(
    markdown: &str,
    base_dir: Option<&Path>,
    preloaded_tables: &BTreeMap<String, TabularData>,
) -> ReproducibleReportResult {
    let mut out_lines: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut queries_executed = 0usize;
    let mut tables_rendered = 0usize;
    let mut charts_rendered = 0usize;

    let lines: Vec<&str> = markdown.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.starts_with("```sql ") || trimmed.starts_with("```data-query") {
            let info = trimmed.trim_start_matches('`').trim();
            let attrs = parse_fence_attrs(info);
            if let Some(source) = attrs.get("source") {
                let mut body = Vec::new();
                i += 1;
                while i < lines.len() && !lines[i].trim().starts_with("```") {
                    body.push(lines[i]);
                    i += 1;
                }
                if i < lines.len() {
                    i += 1; // skip closing ```
                }
                let sql = body.join("\n");
                let render_mode = attrs.get("render").map(String::as_str).unwrap_or("table");
                let chart_type = attrs
                    .get("chart_type")
                    .map(String::as_str)
                    .unwrap_or("bar");
                let title = attrs.get("title").map(String::as_str);

                match load_source_table(source, base_dir, preloaded_tables)
                    .and_then(|tbl| execute_simple_sql(&tbl, &sql))
                {
                    Ok(result) => {
                        queries_executed += 1;
                        if render_mode.eq_ignore_ascii_case("chart") {
                            charts_rendered += 1;
                            out_lines.push(render_chart_fence(&result, chart_type, title));
                        } else {
                            tables_rendered += 1;
                            if let Some(ti) = title {
                                out_lines.push(format!("**{ti}**\n"));
                            }
                            out_lines.push(render_gfm_table(&result));
                        }
                    }
                    Err(err) => {
                        warnings.push(err.clone());
                        out_lines.push(format!("> [!WARNING]\n> Data query error: {err}\n"));
                    }
                }
                continue;
            }
        }
        out_lines.push(lines[i].to_owned());
        i += 1;
    }

    ReproducibleReportResult {
        markdown: out_lines.join("\n") + "\n",
        queries_executed,
        tables_rendered,
        charts_rendered,
        warnings,
    }
}
