// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! Pure-Rust IETF RFC / ASCII Art -> Vector SVG renderer (`ascii-art` / `aasvg` / `ditaa`).
//!
//! Supports two automatic modes:
//! 1. **IETF RFC Packet / Header Diagram** (`0 1 2 3 ...` bit-ruler + `+-+-+` + `| Field |`):
//!    automatically upgrades raw RFC ASCII packet headers into crisp color-coded vector SVG
//!    bitfields with bit ruler ticks.
//! 2. **General Box-and-Arrow Diagram** (`+---+`, `|`, `--->`, `<---`, `v`, `^`):
//!    parses 2D character grids into rounded SVG boxes, arrowed connectors, and floating labels
//!    (similar to IETF `aasvg` / `ditaa`, 100% pure Rust & WASM-safe).

fn esc_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Renders an ASCII art diagram (`ascii-art`, `aasvg`, `ditaa`, `rfc-diagram`) to `(svg_bytes, width_px, height_px)`.
pub(super) fn render_ascii_art_svg(source: &str) -> Option<(Vec<u8>, u32, u32)> {
    let lines: Vec<&str> = source
        .lines()
        .map(|l| l.trim_end())
        .collect();
    if lines.iter().all(|l| l.trim().is_empty()) {
        return None;
    }

    if let Some(svg) = try_render_rfc_packet_svg(&lines) {
        return Some(svg);
    }
    render_box_arrow_svg(&lines)
}

// ============================================================================
// Mode A: IETF RFC Packet / Header Diagram Auto-Upgrade
// ============================================================================

fn is_rfc_border_line(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 9
        && t.starts_with('+')
        && t.ends_with('+')
        && t.chars().all(|c| matches!(c, '+' | '-' | '=' | '~'))
        && t.matches('+').count() >= 2
}

fn try_render_rfc_packet_svg(lines: &[&str]) -> Option<(Vec<u8>, u32, u32)> {
    // Detect at least 2 RFC `+-+-+` border lines of consistent width plus at least 1 `|...|` row
    let border_indices: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| is_rfc_border_line(l))
        .map(|(i, _)| i)
        .collect();
    if border_indices.len() < 2 {
        return None;
    }

    let first_border = lines[border_indices[0]].trim();
    let border_len = first_border.chars().count();
    // Require a bit-ruler line above OR consistent `+-+-+` width >= 17 (at least 8 bits)
    let has_ruler = border_indices[0] > 0
        && lines[..border_indices[0]]
            .iter()
            .any(|l| l.contains("0 1 2 3") || (l.contains('0') && l.contains('1') && l.contains('2')));
    let is_uniform_packet = border_indices
        .iter()
        .all(|&idx| lines[idx].trim().chars().count() == border_len);
    if !has_ruler && !(is_uniform_packet && border_len >= 33) {
        return None;
    }

    // Collect packet rows between consecutive border lines
    let mut packet_rows: Vec<Vec<(usize, usize, String)>> = Vec::new();
    let inner_chars = border_len.saturating_sub(2).max(1);
    let total_bits = ((inner_chars + 1) / 2).clamp(8, 64);

    for pair in border_indices.windows(2) {
        let (b0, b1) = (pair[0], pair[1]);
        if b1 <= b0 + 1 {
            continue;
        }
        // Find the first `|...|` row in this band
        let band_lines: Vec<&str> = lines[b0 + 1..b1]
            .iter()
            .map(|l| l.trim())
            .filter(|l| l.starts_with('|') && l.ends_with('|'))
            .collect();
        if band_lines.is_empty() {
            continue;
        }
        let sample = band_lines[0];
        let bars: Vec<usize> = sample
            .char_indices()
            .filter(|&(_, c)| c == '|')
            .map(|(idx, _)| sample[..idx].chars().count())
            .collect();
        if bars.len() < 2 {
            continue;
        }
        let mut fields = Vec::new();
        for w in bars.windows(2) {
            let c0 = w[0];
            let c1 = w[1];
            let label_parts: Vec<String> = band_lines
                .iter()
                .filter_map(|bl| {
                    let chars: Vec<char> = bl.chars().collect();
                    if c1 <= chars.len() {
                        let s: String = chars[c0 + 1..c1].iter().collect();
                        let t = s.trim();
                        if !t.is_empty() { Some(t.to_owned()) } else { None }
                    } else {
                        None
                    }
                })
                .collect();
            let bit_start = (c0 * total_bits) / (border_len - 1).max(1);
            let bit_end = (c1 * total_bits) / (border_len - 1).max(1);
            fields.push((bit_start, bit_end.max(bit_start + 1), label_parts.join(" ")));
        }
        if !fields.is_empty() {
            packet_rows.push(fields);
        }
    }

    if packet_rows.is_empty() {
        return None;
    }

    let pad_x = 24u32;
    let ruler_h = 34u32;
    let row_h = 46u32;
    let row_gap = 6u32;
    let body_w = 640u32;
    let width = body_w + pad_x * 2;
    let height = ruler_h + (packet_rows.len() as u32) * (row_h + row_gap) + 20;

    let fills = [
        ("#EFF6FF", "#2563EB"),
        ("#F0FDF4", "#16A34A"),
        ("#FEF3C7", "#D97706"),
        ("#F5F3FF", "#7C3AED"),
        ("#FDF2F8", "#DB2777"),
        ("#ECFEFF", "#0891B2"),
    ];

    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">
<rect width="{width}" height="{height}" rx="10" fill="#FFFFFF" stroke="#E2E8F0" stroke-width="1"/>
"##
    );

    // Bit ruler ticks
    let step = if total_bits >= 32 { 8 } else { 4 };
    for b in (0..=total_bits).step_by(step) {
        let x = pad_x as f64 + (b as f64 / total_bits as f64) * (body_w as f64);
        svg.push_str(&format!(
            r##"<line x1="{x:.1}" y1="22" x2="{x:.1}" y2="30" stroke="#94A3B8" stroke-width="1"/>
<text x="{x:.1}" y="18" text-anchor="middle" font-family="ui-monospace,Consolas,monospace" font-size="11" fill="#64748B">{b}</text>
"##
        ));
    }

    let mut color_idx = 0usize;
    for (r_idx, fields) in packet_rows.iter().enumerate() {
        let y = ruler_h + (r_idx as u32) * (row_h + row_gap);
        for (b0, b1, label) in fields {
            let x = pad_x as f64 + (*b0 as f64 / total_bits as f64) * (body_w as f64);
            let w = ((*b1 - *b0) as f64 / total_bits as f64) * (body_w as f64);
            let (bg, border) = fills[color_idx % fills.len()];
            color_idx += 1;
            let cx = x + w / 2.0;
            let cy = y as f64 + (row_h as f64) / 2.0 + 4.0;
            let bits = b1 - b0;
            svg.push_str(&format!(
                r##"<rect x="{:.1}" y="{y}" width="{:.1}" height="{row_h}" rx="6" fill="{bg}" stroke="{border}" stroke-width="1.5"/>
<text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-family="system-ui,-apple-system,sans-serif" font-size="13" font-weight="700" fill="#0F172A">{}</text>
<text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-family="ui-monospace,Consolas,monospace" font-size="10" fill="#64748B">{bits}b</text>
"##,
                x + 1.0,
                (w - 2.0).max(12.0),
                cy - 5.0,
                esc_xml(label),
                cy + 11.0,
            ));
        }
    }

    svg.push_str("</svg>");
    Some((svg.into_bytes(), width, height))
}

// ============================================================================
// Mode B: General Box-and-Arrow ASCII Art (`aasvg` / `ditaa` / RFC diagrams)
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct AsciiBox {
    r0: usize,
    c0: usize,
    r1: usize,
    c1: usize,
}

fn is_corner(ch: char) -> bool {
    matches!(ch, '+' | '┌' | '┐' | '└' | '┘' | '╔' | '╗' | '╚' | '╝')
}

fn is_horiz(ch: char) -> bool {
    matches!(ch, '-' | '=' | '─' | '═')
}

fn is_vert(ch: char) -> bool {
    matches!(ch, '|' | '│' | '║')
}

/// Upper bound on the character grid (`rows * cols`) the box-and-arrow mode allocates.
///
/// The grid is padded to the longest line, so one very long line plus many short ones would
/// otherwise make a small fenced block allocate gigabytes. Larger diagrams fall back to a code block.
const MAX_GRID_CELLS: usize = 200_000;

fn render_box_arrow_svg(lines: &[&str]) -> Option<(Vec<u8>, u32, u32)> {
    let rows = lines.len();
    let cols = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    if rows == 0 || cols == 0 {
        return None;
    }
    if rows.checked_mul(cols).is_none_or(|cells| cells > MAX_GRID_CELLS) {
        return None;
    }

    let mut grid: Vec<Vec<char>> = vec![vec![' '; cols]; rows];
    for (r, line) in lines.iter().enumerate() {
        for (c, ch) in line.chars().enumerate() {
            grid[r][c] = ch;
        }
    }

    // 1. Detect closed rectangular boxes
    let mut boxes: Vec<AsciiBox> = Vec::new();
    for r0 in 0..rows {
        for c0 in 0..cols {
            if !is_corner(grid[r0][c0]) {
                continue;
            }
            // Walk right along horizontal border
            let mut c1 = c0 + 1;
            while c1 < cols && is_horiz(grid[r0][c1]) {
                c1 += 1;
            }
            if c1 >= cols || c1 <= c0 + 1 || !is_corner(grid[r0][c1]) {
                continue;
            }
            // Walk down left and right edges simultaneously
            let mut r1 = r0 + 1;
            while r1 < rows && is_vert(grid[r1][c0]) && is_vert(grid[r1][c1]) {
                r1 += 1;
            }
            if r1 >= rows || r1 <= r0 + 1 {
                continue;
            }
            if is_corner(grid[r1][c0])
                && is_corner(grid[r1][c1])
                && (c0 + 1..c1).all(|c| is_horiz(grid[r1][c]))
            {
                boxes.push(AsciiBox { r0, c0, r1, c1 });
            }
        }
    }

    let cell_w = 10.0f64;
    let cell_h = 20.0f64;
    let pad = 20.0f64;
    let width = ((cols as f64) * cell_w + pad * 2.0).round().clamp(240.0, 1400.0) as u32;
    let height = ((rows as f64) * cell_h + pad * 2.0).round().clamp(120.0, 1000.0) as u32;

    let mut used = vec![vec![false; cols]; rows];
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">
<defs>
  <marker id="arrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
    <path d="M 0 1.5 L 8.5 5 L 0 8.5 z" fill="#2563EB"/>
  </marker>
</defs>
<rect width="{width}" height="{height}" rx="10" fill="#F8FAFC" stroke="#E2E8F0" stroke-width="1"/>
"##
    );

    let box_palettes = [
        ("#FFFFFF", "#2563EB"),
        ("#EFF6FF", "#1D4ED8"),
        ("#F0FDF4", "#15803D"),
        ("#FEF3C7", "#B45309"),
        ("#F5F3FF", "#6D28D9"),
    ];

    // 2. Render detected boxes and mark their cells as consumed
    for (b_idx, b) in boxes.iter().enumerate() {
        let x = pad + (b.c0 as f64) * cell_w;
        let y = pad + (b.r0 as f64) * cell_h;
        let w = ((b.c1 - b.c0) as f64) * cell_w;
        let h = ((b.r1 - b.r0) as f64) * cell_h;
        let (fill, stroke) = box_palettes[b_idx % box_palettes.len()];
        svg.push_str(&format!(
            r##"<rect x="{x:.1}" y="{y:.1}" width="{w:.1}" height="{h:.1}" rx="8" fill="{fill}" stroke="{stroke}" stroke-width="2"/>
"##
        ));

        let mut inner_lines = Vec::new();
        for r in (b.r0 + 1)..b.r1 {
            let s: String = grid[r][(b.c0 + 1)..b.c1].iter().collect();
            let t = s.trim();
            if !t.is_empty() {
                inner_lines.push(t.to_owned());
            }
        }
        let cx = x + w / 2.0;
        let line_step = 16.0f64;
        let start_y = y + h / 2.0 - ((inner_lines.len().saturating_sub(1) as f64) * line_step) / 2.0 + 5.0;
        for (li, txt) in inner_lines.iter().enumerate() {
            let ty = start_y + (li as f64) * line_step;
            let weight = if li == 0 { "700" } else { "400" };
            let fill_txt = if li == 0 { "#0F172A" } else { "#475569" };
            svg.push_str(&format!(
                r##"<text x="{cx:.1}" y="{ty:.1}" text-anchor="middle" font-family="system-ui,-apple-system,sans-serif" font-size="13" font-weight="{weight}" fill="{fill_txt}">{}</text>
"##,
                esc_xml(txt)
            ));
        }

        for r in b.r0..=b.r1 {
            for c in b.c0..=b.c1 {
                used[r][c] = true;
            }
        }
    }

    // 3. Render horizontal connectors & arrows outside boxes
    for r in 0..rows {
        let mut c = 0;
        while c < cols {
            if used[r][c] || !(is_horiz(grid[r][c]) || grid[r][c] == '<') {
                c += 1;
                continue;
            }
            let start = c;
            let has_left_arrow = grid[r][c] == '<';
            if has_left_arrow {
                c += 1;
            }
            let h_start = c;
            while c < cols && !used[r][c] && is_horiz(grid[r][c]) {
                c += 1;
            }
            let has_right_arrow = c < cols && !used[r][c] && grid[r][c] == '>';
            if has_right_arrow {
                c += 1;
            }
            if c - h_start >= 2 || (has_left_arrow || has_right_arrow) && c > start + 1 {
                let y = pad + (r as f64 + 0.5) * cell_h;
                let x1 = pad + (start as f64) * cell_w;
                let x2 = pad + (c as f64) * cell_w;
                let m_start = if has_left_arrow { " marker-start=\"url(#arrow)\"" } else { "" };
                let m_end = if has_right_arrow { " marker-end=\"url(#arrow)\"" } else { "" };
                svg.push_str(&format!(
                    r##"<line x1="{x1:.1}" y1="{y:.1}" x2="{x2:.1}" y2="{y:.1}" stroke="#2563EB" stroke-width="2"{m_start}{m_end}/>
"##
                ));
                for k in start..c {
                    used[r][k] = true;
                }
            } else {
                c = start + 1;
            }
        }
    }

    // 4. Render vertical connectors & arrows outside boxes
    for c in 0..cols {
        let mut r = 0;
        while r < rows {
            if used[r][c] || !(is_vert(grid[r][c]) || grid[r][c] == '^') {
                r += 1;
                continue;
            }
            let start = r;
            let has_up = grid[r][c] == '^';
            if has_up {
                r += 1;
            }
            let v_start = r;
            while r < rows && !used[r][c] && is_vert(grid[r][c]) {
                r += 1;
            }
            let has_down = r < rows && !used[r][c] && matches!(grid[r][c], 'v' | 'V');
            if has_down {
                r += 1;
            }
            if r - v_start >= 1 && (r > start + 1 || has_up || has_down) {
                let x = pad + (c as f64 + 0.5) * cell_w;
                let y1 = pad + (start as f64) * cell_h;
                let y2 = pad + (r as f64) * cell_h;
                let m_start = if has_up { " marker-start=\"url(#arrow)\"" } else { "" };
                let m_end = if has_down { " marker-end=\"url(#arrow)\"" } else { "" };
                svg.push_str(&format!(
                    r##"<line x1="{x:.1}" y1="{y1:.1}" x2="{x:.1}" y2="{y2:.1}" stroke="#2563EB" stroke-width="2"{m_start}{m_end}/>
"##
                ));
                for k in start..r {
                    used[k][c] = true;
                }
            } else {
                r = start + 1;
            }
        }
    }

    // 5. Render remaining floating text labels (edge annotations, captions)
    for r in 0..rows {
        let mut c = 0;
        while c < cols {
            if used[r][c] || grid[r][c].is_whitespace() {
                c += 1;
                continue;
            }
            let start = c;
            let mut text = String::new();
            while c < cols && !used[r][c] {
                if grid[r][c] == ' ' && c + 1 < cols && grid[r][c + 1] == ' ' {
                    break;
                }
                text.push(grid[r][c]);
                c += 1;
            }
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let x = pad + (start as f64) * cell_w;
                let y = pad + (r as f64 + 0.68) * cell_h;
                svg.push_str(&format!(
                    r##"<text x="{x:.1}" y="{y:.1}" font-family="ui-monospace,Consolas,sans-serif" font-size="12" font-weight="600" fill="#334155">{}</text>
"##,
                    esc_xml(trimmed)
                ));
            }
        }
    }

    svg.push_str("</svg>");
    Some((svg.into_bytes(), width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_small_box_diagram() {
        let src = "+-----+     +-----+\n| A   |---->| B   |\n+-----+     +-----+\n";
        let (svg, _, _) = render_ascii_art_svg(src).expect("small diagram renders");
        let svg = String::from_utf8(svg).unwrap();
        assert!(svg.contains("<rect"));
        assert!(svg.contains(">A</text>"));
    }

    #[test]
    fn oversized_grid_falls_back_without_allocating() {
        // One long line plus many short ones would pad to rows * cols cells (~4e10 here).
        let mut src = "x".repeat(200_000);
        src.push('\n');
        src.push_str(&"y\n".repeat(200_000));
        assert!(render_ascii_art_svg(&src).is_none());
    }

    #[test]
    fn escapes_labels() {
        let src = "+---------+\n| <b>&x   |\n+---------+\n";
        let (svg, _, _) = render_ascii_art_svg(src).expect("renders");
        let svg = String::from_utf8(svg).unwrap();
        assert!(!svg.contains("<b>"));
        assert!(svg.contains("&lt;b&gt;&amp;x"));
    }
}
