// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

//! Pure-Rust ISO/IEC 18004 QR Code SVG generator (Versions 1..=10, Byte mode, EC Level M).
//!
//! Used by Markdown fenced ```` ```qr ```` / ```` ```qrcode ```` blocks so decks
//! and documents can embed crisp vector QR codes with zero external dependencies
//! in both native and WASM builds.

use std::fmt::Write as _;

/// Version parameters for Error Correction Level M (Versions 1..=10).
/// Fields: (version, total_codewords, ec_per_block, g1_blocks, g1_data, g2_blocks, g2_data, alignment_coords).
struct VersionSpec {
    version: usize,
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
    align: &'static [usize],
}

const SPECS_M: &[VersionSpec] = &[
    VersionSpec { version: 1, ec_per_block: 10, g1_blocks: 1, g1_data: 16, g2_blocks: 0, g2_data: 0, align: &[] },
    VersionSpec { version: 2, ec_per_block: 16, g1_blocks: 1, g1_data: 28, g2_blocks: 0, g2_data: 0, align: &[6, 18] },
    VersionSpec { version: 3, ec_per_block: 26, g1_blocks: 1, g1_data: 44, g2_blocks: 0, g2_data: 0, align: &[6, 22] },
    VersionSpec { version: 4, ec_per_block: 18, g1_blocks: 2, g1_data: 32, g2_blocks: 0, g2_data: 0, align: &[6, 26] },
    VersionSpec { version: 5, ec_per_block: 24, g1_blocks: 2, g1_data: 43, g2_blocks: 0, g2_data: 0, align: &[6, 30] },
    VersionSpec { version: 6, ec_per_block: 16, g1_blocks: 4, g1_data: 27, g2_blocks: 0, g2_data: 0, align: &[6, 34] },
    VersionSpec { version: 7, ec_per_block: 18, g1_blocks: 4, g1_data: 31, g2_blocks: 0, g2_data: 0, align: &[6, 22, 38] },
    VersionSpec { version: 8, ec_per_block: 22, g1_blocks: 2, g1_data: 38, g2_blocks: 2, g2_data: 39, align: &[6, 24, 42] },
    VersionSpec { version: 9, ec_per_block: 22, g1_blocks: 3, g1_data: 36, g2_blocks: 2, g2_data: 37, align: &[6, 26, 46] },
    VersionSpec { version: 10, ec_per_block: 26, g1_blocks: 4, g1_data: 43, g2_blocks: 1, g2_data: 44, align: &[6, 28, 50] },
];

/// Precomputed 15-bit format information strings for EC Level M (00) and masks 0..=7,
/// already XORed with the ISO mask `0x5412`.
const FORMAT_INFO_M: [u16; 8] = [
    0x5412, 0x5125, 0x5E7C, 0x5B4B, 0x45F9, 0x40CE, 0x4F97, 0x4AA0,
];

/// Precomputed 18-bit version information strings for Versions 7..=10.
const VERSION_INFO_7_10: [u32; 4] = [0x07C94, 0x085BC, 0x09A99, 0x0A4D3];

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D; // x^8 + x^4 + x^3 + x^2 + 1
        }
        b >>= 1;
    }
    res
}

fn rs_generator_poly(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &c) in poly.iter().enumerate() {
            next[i] ^= c;
            next[i + 1] ^= gf_mul(c, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], ec_len: usize) -> Vec<u8> {
    let gpoly = rs_generator_poly(ec_len);
    let mut rem = vec![0u8; ec_len];
    for &byte in data {
        let factor = byte ^ rem[0];
        rem.copy_within(1.., 0);
        rem[ec_len - 1] = 0;
        for i in 0..ec_len {
            rem[i] ^= gf_mul(gpoly[i + 1], factor);
        }
    }
    rem
}

/// Encode `payload` bytes into a square QR module grid (`true` = dark module).
pub(super) fn encode_qr_matrix(payload: &[u8]) -> Option<Vec<Vec<bool>>> {
    if payload.is_empty() {
        return None;
    }
    // Select smallest version whose Byte-mode capacity fits `payload`
    let spec = SPECS_M.iter().find(|s| {
        let total_data = s.g1_blocks * s.g1_data + s.g2_blocks * s.g2_data;
        let header_bits = 4 + if s.version <= 9 { 8 } else { 16 };
        (header_bits + payload.len() * 8) <= total_data * 8
    })?;

    let total_data = spec.g1_blocks * spec.g1_data + spec.g2_blocks * spec.g2_data;
    let mut bits: Vec<bool> = Vec::with_capacity(total_data * 8);
    let push_bits = |bits: &mut Vec<bool>, val: u32, len: usize| {
        for i in (0..len).rev() {
            bits.push(((val >> i) & 1) != 0);
        }
    };
    // Byte mode indicator = 0100
    push_bits(&mut bits, 0b0100, 4);
    let count_bits = if spec.version <= 9 { 8 } else { 16 };
    push_bits(&mut bits, payload.len() as u32, count_bits);
    for &b in payload {
        push_bits(&mut bits, u32::from(b), 8);
    }
    // Terminator (up to 4 zero bits)
    let cap_bits = total_data * 8;
    let term = (cap_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut data_cw: Vec<u8> = Vec::with_capacity(total_data);
    for chunk in bits.chunks(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        data_cw.push(byte);
    }
    let pad_bytes = [0xECu8, 0x11u8];
    let mut pad_i = 0usize;
    while data_cw.len() < total_data {
        data_cw.push(pad_bytes[pad_i % 2]);
        pad_i += 1;
    }

    // Split into RS blocks and compute EC codewords
    let mut data_blocks: Vec<&[u8]> = Vec::new();
    let mut ec_blocks: Vec<Vec<u8>> = Vec::new();
    let mut offset = 0usize;
    for _ in 0..spec.g1_blocks {
        let blk = &data_cw[offset..offset + spec.g1_data];
        offset += spec.g1_data;
        ec_blocks.push(rs_remainder(blk, spec.ec_per_block));
        data_blocks.push(blk);
    }
    for _ in 0..spec.g2_blocks {
        let blk = &data_cw[offset..offset + spec.g2_data];
        offset += spec.g2_data;
        ec_blocks.push(rs_remainder(blk, spec.ec_per_block));
        data_blocks.push(blk);
    }

    // Interleave data codewords, then EC codewords
    let max_data_len = spec.g1_data.max(spec.g2_data);
    let mut final_cw: Vec<u8> = Vec::new();
    for i in 0..max_data_len {
        for blk in &data_blocks {
            if i < blk.len() {
                final_cw.push(blk[i]);
            }
        }
    }
    for i in 0..spec.ec_per_block {
        for ec in &ec_blocks {
            final_cw.push(ec[i]);
        }
    }

    let size = spec.version * 4 + 17;
    let mut grid = vec![vec![false; size]; size];
    let mut is_func = vec![vec![false; size]; size];

    let set_func = |grid: &mut [Vec<bool>], is_func: &mut [Vec<bool>], r: usize, c: usize, dark: bool| {
        grid[r][c] = dark;
        is_func[r][c] = true;
    };

    // Finder patterns + separators
    let finder_origins = [(0usize, 0usize), (0, size - 7), (size - 7, 0)];
    for &(or, oc) in &finder_origins {
        for dr in -1isize..=7 {
            for dc in -1isize..=7 {
                let r = or as isize + dr;
                let c = oc as isize + dc;
                if r < 0 || c < 0 || r >= size as isize || c >= size as isize {
                    continue;
                }
                let in_outer = (0..=6).contains(&dr) && (0..=6).contains(&dc);
                let dark = in_outer
                    && (dr == 0 || dr == 6 || dc == 0 || dc == 6 || ((2..=4).contains(&dr) && (2..=4).contains(&dc)));
                set_func(&mut grid, &mut is_func, r as usize, c as usize, dark);
            }
        }
    }

    // Alignment patterns
    for &ar in spec.align {
        for &ac in spec.align {
            if is_func[ar][ac] {
                continue;
            }
            for dr in -2isize..=2 {
                for dc in -2isize..=2 {
                    let dist = dr.abs().max(dc.abs());
                    let dark = dist != 1;
                    set_func(
                        &mut grid,
                        &mut is_func,
                        (ar as isize + dr) as usize,
                        (ac as isize + dc) as usize,
                        dark,
                    );
                }
            }
        }
    }

    // Timing patterns
    for i in 8..(size - 8) {
        if !is_func[6][i] {
            set_func(&mut grid, &mut is_func, 6, i, i % 2 == 0);
        }
        if !is_func[i][6] {
            set_func(&mut grid, &mut is_func, i, 6, i % 2 == 0);
        }
    }

    // Dark module + reserve format info areas
    set_func(&mut grid, &mut is_func, size - 8, 8, true);
    for i in 0..9 {
        if i != 6 {
            is_func[8][i] = true;
            is_func[i][8] = true;
        }
    }
    for i in 0..8 {
        is_func[8][size - 1 - i] = true;
        is_func[size - 1 - i][8] = true;
    }

    // Version info for versions 7..=10
    if spec.version >= 7 {
        let vbits = VERSION_INFO_7_10[spec.version - 7];
        for i in 0..18 {
            let dark = ((vbits >> i) & 1) != 0;
            let a = i / 3;
            let b = size - 11 + (i % 3);
            set_func(&mut grid, &mut is_func, a, b, dark);
            set_func(&mut grid, &mut is_func, b, a, dark);
        }
    }

    // Place data bits in upward/downward 2-column zig-zag
    let mut bit_idx = 0usize;
    let total_bits = final_cw.len() * 8;
    let mut col = size as isize - 1;
    let mut upward = true;
    while col >= 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..size {
            let row = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let c = (col - dx) as usize;
                if !is_func[row][c] {
                    let dark = if bit_idx < total_bits {
                        ((final_cw[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    grid[row][c] = dark;
                    bit_idx += 1;
                }
            }
        }
        upward = !upward;
        col -= 2;
    }

    // Try all 8 masks and pick the one with lowest penalty score
    let mut best_grid = grid.clone();
    let mut best_penalty = u32::MAX;
    for mask in 0..8usize {
        let mut cand = grid.clone();
        for r in 0..size {
            for c in 0..size {
                if is_func[r][c] {
                    continue;
                }
                let flip = match mask {
                    0 => (r + c) % 2 == 0,
                    1 => r % 2 == 0,
                    2 => c % 3 == 0,
                    3 => (r + c) % 3 == 0,
                    4 => ((r / 2) + (c / 3)) % 2 == 0,
                    5 => ((r * c) % 2) + ((r * c) % 3) == 0,
                    6 => (((r * c) % 2) + ((r * c) % 3)) % 2 == 0,
                    _ => (((r + c) % 2) + ((r * c) % 3)) % 2 == 0,
                };
                if flip {
                    cand[r][c] = !cand[r][c];
                }
            }
        }
        write_format_info(&mut cand, FORMAT_INFO_M[mask]);
        let pen = penalty_score(&cand);
        if pen < best_penalty {
            best_penalty = pen;
            best_grid = cand;
        }
    }

    Some(best_grid)
}

fn write_format_info(grid: &mut [Vec<bool>], fmt: u16) {
    let size = grid.len();
    let bit = |i: usize| ((fmt >> i) & 1) != 0;
    // Top-left around finder
    let coords_a: [(usize, usize); 15] = [
        (8, 0), (8, 1), (8, 2), (8, 3), (8, 4), (8, 5), (8, 7), (8, 8),
        (7, 8), (5, 8), (4, 8), (3, 8), (2, 8), (1, 8), (0, 8),
    ];
    for (idx, &(r, c)) in coords_a.iter().enumerate() {
        grid[r][c] = bit(14 - idx);
    }
    // Split copy (bottom-left & top-right)
    for i in 0..7 {
        grid[size - 1 - i][8] = bit(14 - i);
    }
    for i in 0..8 {
        grid[8][size - 8 + i] = bit(7 - i);
    }
}

fn penalty_score(grid: &[Vec<bool>]) -> u32 {
    let n = grid.len();
    let mut score = 0u32;
    // Rule 1: 5+ consecutive same-color modules in row or col
    for r in 0..n {
        let mut run = 1u32;
        for c in 1..n {
            if grid[r][c] == grid[r][c - 1] {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }
    for c in 0..n {
        let mut run = 1u32;
        for r in 1..n {
            if grid[r][c] == grid[r - 1][c] {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }
    // Rule 2: 2x2 blocks of same color
    for r in 0..(n - 1) {
        for c in 0..(n - 1) {
            let v = grid[r][c];
            if grid[r][c + 1] == v && grid[r + 1][c] == v && grid[r + 1][c + 1] == v {
                score += 3;
            }
        }
    }
    score
}

/// Render a fenced ```` ```qr ```` block into a crisp vector SVG `(bytes, width_px, height_px)`.
/// First non-empty line is the QR payload; optional second line is rendered as a caption below.
pub(super) fn render_qr_svg(content: &str) -> Option<(Vec<u8>, u32, u32)> {
    let mut lines = content.lines().map(str::trim).filter(|l| !l.is_empty());
    let payload = lines.next()?;
    let caption = lines.next();
    let matrix = encode_qr_matrix(payload.as_bytes())?;
    let n = matrix.len();
    let quiet = 4usize;
    let module_px = 10usize;
    let qr_px = (n + quiet * 2) * module_px;
    let caption_h = if caption.is_some() { 38usize } else { 0 };
    let total_w = qr_px;
    let total_h = qr_px + caption_h;

    let mut svg = String::with_capacity(n * n * 16);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total_w} {total_h}" width="{total_w}" height="{total_h}">"#,
    );
    let _ = writeln!(
        svg,
        r##"  <rect width="{total_w}" height="{total_h}" rx="12" fill="#FFFFFF"/>"##,
    );
    let mut path = String::with_capacity(n * n * 10);
    for (r, row) in matrix.iter().enumerate() {
        let y = (r + quiet) * module_px;
        let mut c = 0usize;
        while c < n {
            if row[c] {
                let start = c;
                while c < n && row[c] {
                    c += 1;
                }
                let x = (start + quiet) * module_px;
                let w = (c - start) * module_px;
                let _ = write!(path, "M{x},{y}h{w}v{module_px}h-{w}z");
            } else {
                c += 1;
            }
        }
    }
    let _ = writeln!(svg, r##"  <path d="{path}" fill="#0F172A"/>"##);
    if let Some(cap) = caption {
        let escaped = cap
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let cx = total_w / 2;
        let cy = qr_px + 22;
        let _ = writeln!(
            svg,
            r##"  <text x="{cx}" y="{cy}" text-anchor="middle" font-family="sans-serif" font-size="14" font-weight="600" fill="#334155">{escaped}</text>"##,
        );
    }
    svg.push_str("</svg>\n");
    Some((svg.into_bytes(), total_w as u32, total_h as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_url_qr_with_valid_finder_patterns_and_svg() {
        let mat = encode_qr_matrix(b"https://ibis.sorane.dev").expect("qr matrix");
        let n = mat.len();
        assert!(n >= 25, "expected version >= 2 for 23-byte URL, got {n}");
        // Top-left 7x7 finder border & 3x3 center must be dark
        for i in 0..7 {
            assert!(mat[0][i] && mat[6][i] && mat[i][0] && mat[i][6]);
        }
        assert!(mat[3][3]);
        // Dark module at (size - 8, 8)
        assert!(mat[n - 8][8]);

        let (svg, w, h) = render_qr_svg("https://ibis.sorane.dev\nsoraneDocs").expect("qr svg");
        let text = String::from_utf8(svg).expect("utf8 svg");
        assert!(text.contains("<svg"));
        assert!(text.contains("soraneDocs"));
        assert!(h > w);
    }
}
