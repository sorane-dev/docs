// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Access/Jet SQL to SQLite SQL normalization and fail-closed read-only SQL validation.
//!
//! Kept free of OS/Turso dependencies so it can be shared between native `ibis-vba-runtime`
//! and future `wasm32` Access runtimes.

const MAX_SQL_BYTES: usize = 256 * 1024;
const MAX_REWRITE_DEPTH: usize = 16;

/// Quote a SQLite identifier safely, stripping surrounding Access `[...]` brackets if present.
pub(crate) fn quote_sqlite_ident(raw: &str) -> String {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    format!("\"{}\"", inner.replace('"', "\"\""))
}

/// Normalize Microsoft Access / Jet SQL into SQLite-compatible SQL:
/// - `[Identifier]` -> `"Identifier"`
/// - `"literal"` -> `'literal'` (converting `*`/`?` to `%`/`_` immediately after `LIKE`)
/// - `LIKE 'a*'` -> `LIKE 'a%'`, `LIKE 'a?'` -> `LIKE 'a_'`
/// - `&` string concatenation -> `||` (outside literals and `&H`/`&O` prefixes)
/// - `Nz(x)` -> `COALESCE(x, '')`, `Nz(x, y)` -> `COALESCE(x, y)`
/// - `IIf(c, a, b)` -> `CASE WHEN c THEN a ELSE b END`
/// - `#YYYY/MM/DD#` / `#YYYY-MM-DD#` / `#MM/DD/YYYY#` -> `'YYYY-MM-DD'`
/// - Standalone `True` / `False` -> `1` / `0`
pub(crate) fn normalize_access_sql(sql: &str) -> String {
    normalize_access_sql_inner(sql, 0)
}

fn normalize_access_sql_inner(sql: &str, depth: usize) -> String {
    if depth >= MAX_REWRITE_DEPTH || sql.len() > MAX_SQL_BYTES {
        return sql.to_owned();
    }
    let chars: Vec<char> = sql.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(sql.len() + 16);
    let mut i = 0usize;
    let mut like_next = false;

    while i < len {
        let ch = chars[i];
        // Single-quoted string literal
        if ch == '\'' {
            out.push('\'');
            i += 1;
            while i < len {
                let c = chars[i];
                if c == '\'' {
                    if i + 1 < len && chars[i + 1] == '\'' {
                        out.push_str("''");
                        i += 2;
                        continue;
                    }
                    out.push('\'');
                    i += 1;
                    break;
                }
                if like_next && c == '*' {
                    out.push('%');
                } else if like_next && c == '?' {
                    out.push('_');
                } else {
                    out.push(c);
                }
                i += 1;
            }
            like_next = false;
            continue;
        }

        // Double-quoted Access string literal -> SQLite single-quoted literal
        if ch == '"' {
            let mut lit = String::new();
            i += 1;
            while i < len {
                let c = chars[i];
                if c == '"' {
                    if i + 1 < len && chars[i + 1] == '"' {
                        lit.push('"');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                lit.push(c);
                i += 1;
            }
            if like_next {
                lit = lit.replace('*', "%").replace('?', "_");
            }
            out.push('\'');
            out.push_str(&lit.replace('\'', "''"));
            out.push('\'');
            like_next = false;
            continue;
        }

        // Bracketed identifier `[name]` -> `"name"`
        if ch == '['
            && let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let end = i + 1 + rel_end;
            let inner: String = chars[i + 1..end].iter().collect();
            out.push('"');
            out.push_str(&inner.replace('"', "\"\""));
            out.push('"');
            i = end + 1;
            like_next = false;
            continue;
        }

        // Access date literal `#YYYY-MM-DD#` / `#YYYY/MM/DD#` / `#MM/DD/YYYY#`
        if ch == '#'
            && let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '#')
        {
            let end = i + 1 + rel_end;
            let inner: String = chars[i + 1..end].iter().collect();
            if let Some(iso) = parse_access_date_literal(&inner) {
                out.push('\'');
                out.push_str(&iso);
                out.push('\'');
                i = end + 1;
                like_next = false;
                continue;
            }
        }

        // `&` concatenation operator -> `||`
        if ch == '&' {
            let next = chars.get(i + 1).copied();
            if !matches!(next, Some('H' | 'h' | 'O' | 'o')) {
                out.push_str("||");
                i += 1;
                continue;
            }
        }

        // Identifiers and keywords
        if is_sql_ident_start(ch) {
            let start = i;
            i += 1;
            while i < len && is_sql_ident_part(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let lower = word.to_ascii_lowercase();

            if lower == "like" {
                out.push_str("LIKE");
                like_next = true;
                continue;
            }

            if lower == "nz"
                && chars.get(i) == Some(&'(')
                && let Some(close) = find_matching_paren(&chars, i)
            {
                let inner: String = chars[i + 1..close].iter().collect();
                let args = split_top_level_args(&inner);
                if args.len() == 1 {
                    let a0 = normalize_access_sql_inner(args[0].trim(), depth + 1);
                    out.push_str(&format!("COALESCE({a0}, '')"));
                    i = close + 1;
                    like_next = false;
                    continue;
                }
                if args.len() == 2 {
                    let a0 = normalize_access_sql_inner(args[0].trim(), depth + 1);
                    let a1 = normalize_access_sql_inner(args[1].trim(), depth + 1);
                    out.push_str(&format!("COALESCE({a0}, {a1})"));
                    i = close + 1;
                    like_next = false;
                    continue;
                }
            }

            if lower == "iif"
                && chars.get(i) == Some(&'(')
                && let Some(close) = find_matching_paren(&chars, i)
            {
                let inner: String = chars[i + 1..close].iter().collect();
                let args = split_top_level_args(&inner);
                if args.len() == 3 {
                    let cond = normalize_access_sql_inner(args[0].trim(), depth + 1);
                    let then_v = normalize_access_sql_inner(args[1].trim(), depth + 1);
                    let else_v = normalize_access_sql_inner(args[2].trim(), depth + 1);
                    out.push_str(&format!("CASE WHEN ({cond}) THEN ({then_v}) ELSE ({else_v}) END"));
                    i = close + 1;
                    like_next = false;
                    continue;
                }
            }

            if lower == "true" && !is_dot_qualified(&chars, start) {
                out.push('1');
                like_next = false;
                continue;
            }
            if lower == "false" && !is_dot_qualified(&chars, start) {
                out.push('0');
                like_next = false;
                continue;
            }

            out.push_str(&word);
            if lower != "not" {
                like_next = false;
            }
            continue;
        }

        if !ch.is_whitespace() {
            like_next = false;
        }
        out.push(ch);
        i += 1;
    }

    out.trim_end().trim_end_matches(';').trim().to_owned()
}

/// Fail-closed check that `sql` is a single read-only query statement.
/// Rejects multi-statement SQL (`;` outside string literals), DDL, DML, `ATTACH`, and `PRAGMA`.
pub(crate) fn is_read_only_sql(sql: &str) -> bool {
    let trimmed = strip_leading_sql_comments(sql).trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SQL_BYTES {
        return false;
    }
    if contains_top_level_semicolon(trimmed) {
        return false;
    }
    let first_word: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    matches!(
        first_word.to_ascii_lowercase().as_str(),
        "select" | "with" | "values"
    )
}

/// Fail-closed check for writable SQL statements: forbids `ATTACH` / `DETACH` / `PRAGMA` /
/// multi-statement batches even when write mode is enabled.
pub(crate) fn is_safe_writable_sql(sql: &str) -> bool {
    let trimmed = strip_leading_sql_comments(sql).trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SQL_BYTES {
        return false;
    }
    if contains_top_level_semicolon(trimmed) {
        return false;
    }
    let first_word: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    matches!(
        first_word.to_ascii_lowercase().as_str(),
        "select" | "with" | "values" | "insert" | "update" | "delete"
    )
}

fn strip_leading_sql_comments(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start();
        if let Some(rest) = sql.strip_prefix("--") {
            sql = rest.split_once('\n').map_or("", |(_, after)| after);
        } else if let Some(rest) = sql.strip_prefix("/*") {
            sql = rest.split_once("*/").map_or("", |(_, after)| after);
        } else {
            return sql;
        }
    }
}

fn contains_top_level_semicolon(sql: &str) -> bool {
    let mut chars = sql.trim_end().trim_end_matches(';').chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                } else {
                    in_single = false;
                }
            }
        } else if in_double {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                } else {
                    in_double = false;
                }
            }
        } else if c == '\'' {
            in_single = true;
        } else if c == '"' {
            in_double = true;
        } else if c == ';' {
            return true;
        }
    }
    false
}

fn is_sql_ident_start(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

fn is_sql_ident_part(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

fn is_dot_qualified(chars: &[char], start: usize) -> bool {
    let mut i = start;
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    i > 0 && chars[i - 1] == '.'
}

fn find_matching_paren(chars: &[char], open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = open_idx;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                if i + 1 < chars.len() && chars[i + 1] == '\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if ch == '"' {
                if i + 1 < chars.len() && chars[i + 1] == '"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
        } else if ch == '\'' {
            in_single = true;
        } else if ch == '"' {
            in_double = true;
        } else if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn split_top_level_args(inner: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let chars: Vec<char> = inner.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            cur.push(ch);
            if ch == '\'' {
                if i + 1 < chars.len() && chars[i + 1] == '\'' {
                    cur.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            cur.push(ch);
            if ch == '"' {
                if i + 1 < chars.len() && chars[i + 1] == '"' {
                    cur.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                in_double = false;
            }
        } else if ch == '\'' {
            in_single = true;
            cur.push(ch);
        } else if ch == '"' {
            in_double = true;
            cur.push(ch);
        } else if ch == '(' {
            depth += 1;
            cur.push(ch);
        } else if ch == ')' {
            depth = depth.saturating_sub(1);
            cur.push(ch);
        } else if ch == ',' && depth == 0 {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
        i += 1;
    }
    if !cur.trim().is_empty() || !out.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_access_date_literal(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (date_part, time_part) = match trimmed.split_once(' ') {
        Some((d, t)) => (d.trim(), Some(t.trim())),
        None => (trimmed, None),
    };
    let sep = if date_part.contains('-') {
        '-'
    } else if date_part.contains('/') {
        '/'
    } else {
        return None;
    };
    let parts: Vec<&str> = date_part.split(sep).collect();
    if parts.len() != 3 {
        return None;
    }
    let a: u32 = parts[0].parse().ok()?;
    let b: u32 = parts[1].parse().ok()?;
    let c: u32 = parts[2].parse().ok()?;
    let (y, m, d) = if parts[0].len() == 4 {
        (a, b, c)
    } else if parts[2].len() == 4 {
        (c, a, b)
    } else {
        return None;
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    match time_part {
        Some(t) if !t.is_empty() => Some(format!("{y:04}-{m:02}-{d:02} {t}")),
        _ => Some(format!("{y:04}-{m:02}-{d:02}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_access_sql_constructs_and_japanese_identifiers() {
        let sql = r#"SELECT [漢字], Nz([音読み]), Nz([画数], 0), IIf([領域]='0', "内字", "外字") FROM [文字属性辞書] WHERE [MJ文字図形名] Like "MH*" AND [フラグ] = True AND [コード] = 'A' & 'B';"#;
        let out = normalize_access_sql(sql);
        assert_eq!(
            out,
            r#"SELECT "漢字", COALESCE("音読み", ''), COALESCE("画数", 0), CASE WHEN ("領域"='0') THEN ('内字') ELSE ('外字') END FROM "文字属性辞書" WHERE "MJ文字図形名" LIKE 'MH%' AND "フラグ" = 1 AND "コード" = 'A' || 'B'"#
        );
    }

    #[test]
    fn normalizes_date_literals_and_validates_read_only_safety() {
        assert_eq!(
            normalize_access_sql("SELECT * FROM [t] WHERE [d] >= #2026/04/01#"),
            "SELECT * FROM \"t\" WHERE \"d\" >= '2026-04-01'"
        );
        assert_eq!(
            normalize_access_sql("SELECT * FROM [t] WHERE [d] = #12/28/2026#"),
            "SELECT * FROM \"t\" WHERE \"d\" = '2026-12-28'"
        );
        assert!(is_read_only_sql("SELECT 1"));
        assert!(is_read_only_sql("  -- comment\nWITH x AS (SELECT 1) SELECT * FROM x;"));
        assert!(!is_read_only_sql("SELECT 1; DROP TABLE t"));
        assert!(!is_read_only_sql("ATTACH DATABASE '/etc/passwd' AS x"));
        assert!(!is_read_only_sql("DELETE FROM t"));
        assert!(is_safe_writable_sql("UPDATE \"t\" SET \"v\" = 1 WHERE \"id\" = 2"));
        assert!(!is_safe_writable_sql("PRAGMA writable_schema = ON"));
    }
}
