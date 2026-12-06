// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Pure-Rust Graphviz (`dot` / `graphviz`) and D2 (`d2`) diagram renderers.
//!
//! Translates DOT and D2 graph syntax (directions, node labels/shapes, edge
//! labels/styles, and nested clusters/containers) into the built-in pure-Rust
//! Mermaid flowchart renderer so both formats render identically in native and
//! WASM builds with zero external binaries.

use std::collections::HashMap;
use std::fmt::Write as _;

/// Render a fenced ```` ```dot ```` / ```` ```graphviz ```` block to crisp vector SVG.
pub(super) fn render_dot_svg(src: &str) -> Option<(Vec<u8>, u32, u32)> {
    let mmd = dot_to_mermaid(src)?;
    match crate::mermaid::render_mermaid(&mmd)? {
        crate::mermaid::MermaidOutput::Svg { bytes, width_px, height_px } => {
            Some((bytes, width_px, height_px))
        }
        _ => None,
    }
}

/// Render a fenced ```` ```d2 ```` block to crisp vector SVG.
pub(super) fn render_d2_svg(src: &str) -> Option<(Vec<u8>, u32, u32)> {
    let mmd = d2_to_mermaid(src)?;
    match crate::mermaid::render_mermaid(&mmd)? {
        crate::mermaid::MermaidOutput::Svg { bytes, width_px, height_px } => {
            Some((bytes, width_px, height_px))
        }
        _ => None,
    }
}

fn sanitize_id(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(['"', '\'']);
    let mut out = String::with_capacity(trimmed.len() + 2);
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else if ch == '-' || ch == '.' || ch == ' ' {
            out.push('_');
        } else {
            let _ = write!(out, "u{:x}", ch as u32);
        }
    }
    if out.is_empty() || out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        out.insert(0, 'n');
    }
    out
}

fn escape_label(raw: &str) -> String {
    raw.trim()
        .trim_matches(['"', '\''])
        .replace("\\n", "<br/>")
        .replace('"', "'")
}

fn format_mermaid_node(id: &str, label: &str, shape: Option<&str>) -> String {
    let esc = escape_label(label);
    match shape.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("cylinder" | "database" | "db") => format!("{id}[(\"{esc}\")]"),
        Some("diamond" | "decision") => format!("{id}{{\"{esc}\"}}"),
        Some("circle" | "doublecircle" | "oval" | "ellipse") => format!("{id}((\"{esc}\"))"),
        Some("hexagon") => format!("{id}{{{{\"{esc}\"}}}}"),
        Some("rounded" | "stadium" | "pill" | "Mrecord") => format!("{id}(\"{esc}\")"),
        _ => format!("{id}[\"{esc}\"]"),
    }
}

// ============================================================================
// Graphviz DOT -> Mermaid flowchart
// ============================================================================

fn strip_dot_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut in_quote = false;
    while i < n {
        if in_quote {
            out.push(chars[i]);
            if chars[i] == '\\' && i + 1 < n {
                i += 1;
                out.push(chars[i]);
            } else if chars[i] == '"' {
                in_quote = false;
            }
            i += 1;
            continue;
        }
        if chars[i] == '"' {
            in_quote = true;
            out.push(chars[i]);
            i += 1;
        } else if chars[i] == '/' && i + 1 < n && chars[i + 1] == '/' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
        } else if chars[i] == '/' && i + 1 < n && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < n && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(n);
        } else if chars[i] == '#' && (i == 0 || chars[i - 1] == '\n') {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn parse_dot_attrs(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let inner = raw.trim().trim_start_matches('[').trim_end_matches(']');
    let chars: Vec<char> = inner.chars().collect();
    let n = chars.len();
    let mut i = 0;
    while i < n {
        while i < n && (chars[i].is_whitespace() || chars[i] == ',' || chars[i] == ';') {
            i += 1;
        }
        let k_start = i;
        while i < n && chars[i] != '=' && !chars[i].is_whitespace() && chars[i] != ',' && chars[i] != ';' {
            i += 1;
        }
        let key: String = chars[k_start..i].iter().collect();
        while i < n && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= n || chars[i] != '=' {
            continue;
        }
        i += 1; // skip '='
        while i < n && chars[i].is_whitespace() {
            i += 1;
        }
        let val = if i < n && chars[i] == '"' {
            i += 1;
            let mut v = String::new();
            while i < n && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < n {
                    i += 1;
                    if chars[i] == 'n' {
                        v.push_str("\\n");
                    } else {
                        v.push(chars[i]);
                    }
                } else {
                    v.push(chars[i]);
                }
                i += 1;
            }
            if i < n {
                i += 1;
            }
            v
        } else {
            let v_start = i;
            while i < n && !chars[i].is_whitespace() && chars[i] != ',' && chars[i] != ';' && chars[i] != ']' {
                i += 1;
            }
            chars[v_start..i].iter().collect()
        };
        if !key.is_empty() {
            map.insert(key.to_ascii_lowercase(), val);
        }
    }
    map
}

fn split_dot_attr_tail(stmt: &str) -> (&str, HashMap<String, String>) {
    let s = stmt.trim();
    if let Some(open) = s.rfind('[')
        && s.ends_with(']')
    {
        let attrs = parse_dot_attrs(&s[open..]);
        return (s[..open].trim(), attrs);
    }
    (s, HashMap::new())
}

pub(super) fn dot_to_mermaid(src: &str) -> Option<String> {
    let cleaned = strip_dot_comments(src);
    let body = if let Some(first_brace) = cleaned.find('{')
        && let Some(last_brace) = cleaned.rfind('}')
        && last_brace > first_brace
    {
        &cleaned[first_brace + 1..last_brace]
    } else {
        cleaned.as_str()
    };

    let mut direction = "TD";
    let mut lines: Vec<String> = Vec::new();
    let mut node_count = 0usize;
    let mut edge_count = 0usize;
    let mut subgraph_depth = 0usize;

    // Normalize line-by-line (splitting `;` outside quotes)
    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "}" {
            if subgraph_depth > 0 {
                subgraph_depth -= 1;
                lines.push(format!("{}end", "  ".repeat(subgraph_depth + 1)));
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("subgraph").filter(|r| r.starts_with(char::is_whitespace) || r.starts_with('{')) {
            let name_part = rest.trim().trim_end_matches('{').trim();
            let sg_id = sanitize_id(if name_part.is_empty() { "cluster" } else { name_part });
            let sg_label = escape_label(name_part.trim_start_matches("cluster_"));
            let indent = "  ".repeat(subgraph_depth + 1);
            if sg_label.is_empty() {
                lines.push(format!("{indent}subgraph {sg_id}"));
            } else {
                lines.push(format!("{indent}subgraph {sg_id}[\"{sg_label}\"]"));
            }
            subgraph_depth += 1;
            continue;
        }

        // Split multiple `;`-separated statements on one line (ignoring quotes)
        let mut stmts = Vec::new();
        let mut cur = String::new();
        let mut in_q = false;
        let mut in_br = 0usize;
        for ch in trimmed.chars() {
            match ch {
                '"' => {
                    in_q = !in_q;
                    cur.push(ch);
                }
                '[' if !in_q => {
                    in_br += 1;
                    cur.push(ch);
                }
                ']' if !in_q => {
                    in_br = in_br.saturating_sub(1);
                    cur.push(ch);
                }
                ';' if !in_q && in_br == 0 => {
                    if !cur.trim().is_empty() {
                        stmts.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(ch),
            }
        }
        if !cur.trim().is_empty() {
            stmts.push(cur);
        }

        let indent = "  ".repeat(subgraph_depth + 1);
        for stmt in stmts {
            let st = stmt.trim();
            if st.is_empty() || st == "}" {
                continue;
            }
            let low = st.to_ascii_lowercase();
            // Graph-level attributes
            if let Some(rhs) = low.strip_prefix("rankdir").and_then(|r| r.trim().strip_prefix('=')) {
                match rhs.trim().trim_matches(['"', '\'']) {
                    "lr" => direction = "LR",
                    "rl" => direction = "RL",
                    "bt" => direction = "BT",
                    _ => direction = "TD",
                }
                continue;
            }
            if low.starts_with("graph ") || low.starts_with("graph[") || low.starts_with("node ") || low.starts_with("node[") || low.starts_with("edge ") || low.starts_with("edge[") {
                continue;
            }
            if low.starts_with("label") && st.contains('=') && !st.contains("->") && !st.contains("--") {
                continue;
            }

            let (head, attrs) = split_dot_attr_tail(st);
            let is_directed = head.contains("->");
            let is_undirected = !is_directed && head.contains("--");
            if is_directed || is_undirected {
                let op = if is_directed { "->" } else { "--" };
                let parts: Vec<&str> = head.split(op).map(str::trim).filter(|p| !p.is_empty()).collect();
                if parts.len() >= 2 {
                    let is_dashed = attrs
                        .get("style")
                        .is_some_and(|s| s.eq_ignore_ascii_case("dashed") || s.eq_ignore_ascii_case("dotted"));
                    let arrow = match (is_directed, is_dashed) {
                        (true, true) => "-.->",
                        (true, false) => "-->",
                        (false, true) => "-.-",
                        (false, false) => "---",
                    };
                    let edge_label = attrs.get("label").map(|l| escape_label(l)).filter(|l| !l.is_empty());
                    for win in parts.windows(2) {
                        let lhs_nodes = expand_dot_node_group(win[0]);
                        let rhs_nodes = expand_dot_node_group(win[1]);
                        for a in &lhs_nodes {
                            for b in &rhs_nodes {
                                let a_id = sanitize_id(a);
                                let b_id = sanitize_id(b);
                                if let Some(lbl) = &edge_label {
                                    lines.push(format!("{indent}{a_id} {arrow}|\"{lbl}\"| {b_id}"));
                                } else {
                                    lines.push(format!("{indent}{a_id} {arrow} {b_id}"));
                                }
                                edge_count += 1;
                            }
                        }
                    }
                }
            } else if !head.is_empty() && !head.contains('=') {
                let id = sanitize_id(head);
                let label = attrs
                    .get("label")
                    .map(String::as_str)
                    .unwrap_or_else(|| head.trim().trim_matches(['"', '\'']));
                let shape = attrs.get("shape").map(String::as_str);
                lines.push(format!("{indent}{}", format_mermaid_node(&id, label, shape)));
                node_count += 1;
            }
        }
    }
    while subgraph_depth > 0 {
        subgraph_depth -= 1;
        lines.push(format!("{}end", "  ".repeat(subgraph_depth + 1)));
    }
    if node_count == 0 && edge_count == 0 {
        return None;
    }
    let mut out = format!("flowchart {direction}\n");
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    Some(out)
}

fn expand_dot_node_group(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        trimmed[1..trimmed.len() - 1]
            .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_matches(['"', '\'']).to_string())
            .collect()
    } else {
        vec![trimmed.trim_matches(['"', '\'']).to_string()]
    }
}

// ============================================================================
// D2 -> Mermaid flowchart
// ============================================================================

#[derive(Default)]
struct D2NodeMeta {
    label: Option<String>,
    shape: Option<String>,
}

pub(super) fn d2_to_mermaid(src: &str) -> Option<String> {
    let mut direction = "LR";
    let mut out_lines: Vec<String> = Vec::new();
    let mut node_meta: HashMap<String, D2NodeMeta> = HashMap::new();
    let mut declared_order: Vec<(usize, String)> = Vec::new();
    let mut container_stack: Vec<(String, bool)> = Vec::new(); // (id, is_subgraph)
    let mut edge_count = 0usize;

    for raw_line in src.lines() {
        // Strip `#` comments outside quotes
        let line = strip_d2_comment(raw_line).trim().to_string();
        if line.is_empty() {
            continue;
        }
        if line == "}" {
            if let Some((_id, is_sub)) = container_stack.pop()
                && is_sub
            {
                let indent = "  ".repeat(container_stack.iter().filter(|c| c.1).count() + 1);
                out_lines.push(format!("{indent}end"));
            }
            continue;
        }

        // Split `;`-separated statements on one line
        for stmt in line.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if stmt == "}" {
                if let Some((_id, is_sub)) = container_stack.pop()
                    && is_sub
                {
                    let indent = "  ".repeat(container_stack.iter().filter(|c| c.1).count() + 1);
                    out_lines.push(format!("{indent}end"));
                }
                continue;
            }
            if let Some(dir) = stmt.strip_prefix("direction:") {
                match dir.trim().to_ascii_lowercase().as_str() {
                    "right" | "lr" => direction = "LR",
                    "left" | "rl" => direction = "RL",
                    "down" | "td" | "tb" => direction = "TD",
                    "up" | "bt" => direction = "BT",
                    _ => {}
                }
                continue;
            }

            // Inside a node property block (e.g. `db: PostgreSQL { shape: cylinder }`)
            if let Some((cur_id, false)) = container_stack.last() {
                if let Some((k, v)) = stmt.split_once(':') {
                    let key = k.trim().to_ascii_lowercase();
                    let val = v.trim().trim_matches(['"', '\'']).to_string();
                    let meta = node_meta.entry(cur_id.clone()).or_default();
                    if key == "shape" {
                        meta.shape = Some(val);
                    } else if key == "label" {
                        meta.label = Some(val);
                    }
                }
                continue;
            }

            // Property shorthand like `db.shape: cylinder`
            if let Some((lhs, rhs)) = stmt.split_once(':')
                && !lhs.contains("->")
                && !lhs.contains("<-")
                && !lhs.contains("--")
                && let Some((node_raw, prop)) = lhs.trim().rsplit_once('.')
                && matches!(prop.trim().to_ascii_lowercase().as_str(), "shape" | "label")
            {
                let nid = sanitize_id(node_raw);
                let meta = node_meta.entry(nid).or_default();
                let val = rhs.trim().trim_matches(['"', '\'']).to_string();
                if prop.trim().eq_ignore_ascii_case("shape") {
                    meta.shape = Some(val);
                } else {
                    meta.label = Some(val);
                }
                continue;
            }

            let indent = "  ".repeat(container_stack.iter().filter(|c| c.1).count() + 1);

            // Edge statement (`a -> b`, `a <-> b: label`, `a -- b: label`, chained `a -> b -> c: label`)
            if let Some(edge_lines) = parse_d2_edge(stmt, &indent) {
                edge_count += edge_lines.len();
                out_lines.extend(edge_lines);
                continue;
            }

            // Container or node block opening (`name: "Label" {` or `name {`)
            if let Some(before_brace) = stmt.strip_suffix('{') {
                let head = before_brace.trim();
                let (raw_id, raw_label) = match head.split_once(':') {
                    Some((id, lbl)) => (id.trim(), Some(lbl.trim().trim_matches(['"', '\'']))),
                    None => (head, None),
                };
                let id = sanitize_id(raw_id);
                let label = raw_label
                    .filter(|s| !s.is_empty())
                    .unwrap_or(raw_id.trim_matches(['"', '\'']));
                // Peek if this block is likely a node property block (contains `shape:` only) or a subgraph container.
                let is_node_props = is_d2_node_prop_block(src, stmt);
                if is_node_props {
                    let meta = node_meta.entry(id.clone()).or_default();
                    meta.label = Some(label.to_string());
                    declared_order.push((out_lines.len(), id.clone()));
                    out_lines.push(format!("{indent}__NODE_PLACEHOLDER__{id}"));
                    container_stack.push((id, false));
                } else {
                    let esc = escape_label(label);
                    out_lines.push(format!("{indent}subgraph {id}[\"{esc}\"]"));
                    container_stack.push((id, true));
                }
                continue;
            }

            // Plain node declaration (`web: "Web App"` or `web`)
            if let Some((raw_id, raw_lbl)) = stmt.split_once(':') {
                let id = sanitize_id(raw_id);
                let lbl = raw_lbl.trim().trim_matches(['"', '\'']);
                let meta = node_meta.entry(id.clone()).or_default();
                if !lbl.is_empty() {
                    meta.label = Some(lbl.to_string());
                }
                declared_order.push((out_lines.len(), id.clone()));
                out_lines.push(format!("{indent}__NODE_PLACEHOLDER__{id}"));
            } else {
                let id = sanitize_id(stmt);
                let meta = node_meta.entry(id.clone()).or_default();
                meta.label.get_or_insert_with(|| stmt.trim_matches(['"', '\'']).to_string());
                declared_order.push((out_lines.len(), id.clone()));
                out_lines.push(format!("{indent}__NODE_PLACEHOLDER__{id}"));
            }
        }
    }

    while let Some((_id, is_sub)) = container_stack.pop() {
        if is_sub {
            let indent = "  ".repeat(container_stack.iter().filter(|c| c.1).count() + 1);
            out_lines.push(format!("{indent}end"));
        }
    }

    // Materialize node placeholders with any collected shape/label metadata
    for (line_idx, id) in declared_order {
        if let Some(line) = out_lines.get_mut(line_idx)
            && let Some(pos) = line.find("__NODE_PLACEHOLDER__")
        {
            let indent = &line[..pos];
            let meta = node_meta.get(&id);
            let label = meta
                .and_then(|m| m.label.as_deref())
                .unwrap_or(&id);
            let shape = meta.and_then(|m| m.shape.as_deref());
            *line = format!("{indent}{}", format_mermaid_node(&id, label, shape));
        }
    }

    if edge_count == 0 && node_meta.is_empty() {
        return None;
    }

    let mut out = format!("flowchart {direction}\n");
    for line in out_lines {
        out.push_str(&line);
        out.push('\n');
    }
    Some(out)
}

fn strip_d2_comment(line: &str) -> &str {
    let mut in_q = false;
    for (idx, ch) in line.char_indices() {
        if ch == '"' {
            in_q = !in_q;
        } else if ch == '#' && !in_q {
            return &line[..idx];
        }
    }
    line
}

fn is_d2_node_prop_block(full_src: &str, open_stmt: &str) -> bool {
    let Some(pos) = full_src.find(open_stmt) else {
        return false;
    };
    let rest = &full_src[pos + open_stmt.len()..];
    let mut saw_prop = false;
    for line in rest.lines() {
        let t = strip_d2_comment(line).trim();
        if t.is_empty() {
            continue;
        }
        if t == "}" {
            return saw_prop;
        }
        if t.contains("->") || t.contains("--") || t.ends_with('{') {
            return false;
        }
        if let Some((k, _)) = t.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            if matches!(key.as_str(), "shape" | "label" | "icon" | "tooltip" | "link") || key.starts_with("style.") {
                saw_prop = true;
            } else {
                return false;
            }
        } else {
            return false;
        }
    }
    false
}

fn parse_d2_edge(stmt: &str, indent: &str) -> Option<Vec<String>> {
    // Split optional `: label` suffix outside quotes
    let (expr, label) = split_d2_edge_label(stmt);
    let (op, arrow) = if expr.contains("<->") {
        ("<->", "<-->")
    } else if expr.contains("->") {
        ("->", "-->")
    } else if expr.contains("<-") {
        ("<-", "<--")
    } else if expr.contains("--") {
        ("--", "---")
    } else {
        return None;
    };
    let parts: Vec<&str> = expr.split(op).map(str::trim).filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    let esc_lbl = label.map(escape_label).filter(|s| !s.is_empty());
    let mut lines = Vec::new();
    for win in parts.windows(2) {
        let a = sanitize_id(win[0].rsplit('.').next().unwrap_or(win[0]));
        let b = sanitize_id(win[1].rsplit('.').next().unwrap_or(win[1]));
        if let Some(lbl) = &esc_lbl {
            lines.push(format!("{indent}{a} {arrow}|\"{lbl}\"| {b}"));
        } else {
            lines.push(format!("{indent}{a} {arrow} {b}"));
        }
    }
    Some(lines)
}

fn split_d2_edge_label(stmt: &str) -> (&str, Option<&str>) {
    let mut in_q = false;
    for (idx, ch) in stmt.char_indices() {
        if ch == '"' {
            in_q = !in_q;
        } else if ch == ':' && !in_q {
            return (stmt[..idx].trim(), Some(stmt[idx + 1..].trim()));
        }
    }
    (stmt.trim(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_graphviz_dot_with_clusters_and_shapes_to_svg() {
        let dot = r#"
digraph G {
  rankdir=LR;
  client [label="Browser", shape=rounded];
  subgraph cluster_backend {
    api [label="API Gateway", shape=box];
    db [label="PostgreSQL", shape=cylinder];
    api -> db [label="SQL"];
  }
  client -> api [label="HTTPS"];
}
"#;
        let mmd = dot_to_mermaid(dot).expect("dot to mermaid");
        assert!(mmd.starts_with("flowchart LR"));
        assert!(mmd.contains("subgraph"));
        let (svg, w, h) = render_dot_svg(dot).expect("dot svg");
        let text = String::from_utf8(svg).expect("utf8");
        assert!(text.contains("<svg") && w > 0 && h > 0);
        assert!(text.contains("PostgreSQL"));
    }

    #[test]
    fn renders_d2_with_containers_and_cylinder_to_svg() {
        let d2 = r#"
direction: right
client: "Web Client"
vpc: "Cloud VPC" {
  api: "API Server"
  db: "Primary DB" {
    shape: cylinder
  }
  api -> db: "SQL"
}
client -> vpc.api: "HTTPS"
"#;
        let mmd = d2_to_mermaid(d2).expect("d2 to mermaid");
        assert!(mmd.starts_with("flowchart LR"));
        assert!(mmd.contains("db[(\"Primary DB\")]"));
        let (svg, w, h) = render_d2_svg(d2).expect("d2 svg");
        let text = String::from_utf8(svg).expect("utf8");
        assert!(text.contains("<svg") && w > 0 && h > 0);
        assert!(text.contains("Primary DB"));
    }
}
