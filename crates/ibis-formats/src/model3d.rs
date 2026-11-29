//! 3D mesh formats (`.stl` ASCII/Binary, `.obj` Wavefront, `.glb` glTF 2.0 Binary) inspector and isometric SVG renderer.

use crate::Error;

#[derive(Debug, Clone, PartialEq)]
pub struct Model3dSummary {
    pub format_label: String,
    pub vertex_count: usize,
    pub face_count: usize,
    pub min_xyz: [f64; 3],
    pub max_xyz: [f64; 3],
    pub object_names: Vec<String>,
    pub triangles: Vec<[[f64; 3]; 3]>,
    pub base_color: Option<[u8; 3]>,
}

fn is_binary_stl(data: &[u8]) -> bool {
    if data.len() < 84 || data.starts_with(b"PK") || data.starts_with(b"glTF") || data.starts_with(b"\xD0\xCF\x11\xE0") {
        return false;
    }
    let tri_count = u32::from_le_bytes(data[80..84].try_into().unwrap()) as usize;
    tri_count > 0 && 84usize.saturating_add(tri_count.saturating_mul(50)) == data.len()
}

fn is_ascii_stl(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(512)]);
    head.trim_start().starts_with("solid ") && head.contains("facet normal")
}

fn is_obj(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]);
    let mut has_v = false;
    let mut has_f = false;
    for line in head.lines() {
        let t = line.trim_start();
        if t.starts_with("v ") {
            has_v = true;
        } else if t.starts_with("f ") {
            has_f = true;
        }
    }
    has_v && has_f
}

fn is_glb(data: &[u8]) -> bool {
    data.len() >= 12
        && data.starts_with(b"glTF")
        && u32::from_le_bytes(data[4..8].try_into().unwrap()) == 2
}

/// Returns true when `data` is `.stl`, `.obj`, or `.glb`.
pub fn is_model3d(data: &[u8]) -> bool {
    is_glb(data) || is_ascii_stl(data) || is_binary_stl(data) || is_obj(data)
}

fn parse_binary_stl(data: &[u8]) -> Result<Model3dSummary, Error> {
    let tri_count = u32::from_le_bytes(data[80..84].try_into().unwrap()) as usize;
    let mut min_xyz = [f64::INFINITY; 3];
    let mut max_xyz = [f64::NEG_INFINITY; 3];
    let mut triangles = Vec::with_capacity(tri_count.min(2000));

    for i in 0..tri_count {
        let off = 84 + i * 50;
        let mut tri = [[0.0f64; 3]; 3];
        for v in 0..3 {
            let voff = off + 12 + v * 12;
            for k in 0..3 {
                let f = f32::from_le_bytes(data[voff + k * 4..voff + k * 4 + 4].try_into().unwrap()) as f64;
                tri[v][k] = f;
                min_xyz[k] = min_xyz[k].min(f);
                max_xyz[k] = max_xyz[k].max(f);
            }
        }
        if triangles.len() < 2000 {
            triangles.push(tri);
        }
    }

    Ok(Model3dSummary {
        format_label: "Binary STL (.stl)".to_string(),
        vertex_count: tri_count * 3,
        face_count: tri_count,
        min_xyz,
        max_xyz,
        object_names: Vec::new(),
        triangles,
        base_color: None,
    })
}

fn parse_ascii_stl(data: &[u8]) -> Result<Model3dSummary, Error> {
    let text = String::from_utf8_lossy(data);
    let mut min_xyz = [f64::INFINITY; 3];
    let mut max_xyz = [f64::NEG_INFINITY; 3];
    let mut triangles = Vec::new();
    let mut cur = Vec::new();
    let mut face_count = 0usize;

    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("vertex ") {
            let nums: Vec<f64> = rest
                .split_whitespace()
                .filter_map(|s| s.parse::<f64>().ok())
                .collect();
            if nums.len() >= 3 {
                let p = [nums[0], nums[1], nums[2]];
                for k in 0..3 {
                    min_xyz[k] = min_xyz[k].min(p[k]);
                    max_xyz[k] = max_xyz[k].max(p[k]);
                }
                cur.push(p);
                if cur.len() == 3 {
                    face_count += 1;
                    if triangles.len() < 2000 {
                        triangles.push([cur[0], cur[1], cur[2]]);
                    }
                    cur.clear();
                }
            }
        }
    }

    Ok(Model3dSummary {
        format_label: "ASCII STL (.stl)".to_string(),
        vertex_count: face_count * 3,
        face_count,
        min_xyz,
        max_xyz,
        object_names: Vec::new(),
        triangles,
        base_color: None,
    })
}

fn parse_obj(data: &[u8]) -> Result<Model3dSummary, Error> {
    let text = String::from_utf8_lossy(data);
    let mut verts: Vec<[f64; 3]> = Vec::new();
    let mut min_xyz = [f64::INFINITY; 3];
    let mut max_xyz = [f64::NEG_INFINITY; 3];
    let mut triangles = Vec::new();
    let mut object_names = Vec::new();
    let mut face_count = 0usize;

    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("v ") {
            let nums: Vec<f64> = rest
                .split_whitespace()
                .filter_map(|s| s.parse::<f64>().ok())
                .collect();
            if nums.len() >= 3 {
                let p = [nums[0], nums[1], nums[2]];
                for k in 0..3 {
                    min_xyz[k] = min_xyz[k].min(p[k]);
                    max_xyz[k] = max_xyz[k].max(p[k]);
                }
                verts.push(p);
            }
        } else if let Some(rest) = t.strip_prefix("o ").or_else(|| t.strip_prefix("g ")) {
            let name = rest.trim();
            if !name.is_empty() && object_names.len() < 30 {
                object_names.push(name.to_string());
            }
        } else if let Some(rest) = t.strip_prefix("f ") {
            let idxs: Vec<usize> = rest
                .split_whitespace()
                .filter_map(|tok| tok.split('/').next()?.parse::<isize>().ok())
                .filter_map(|i| {
                    if i > 0 {
                        Some((i - 1) as usize)
                    } else if i < 0 {
                        verts.len().checked_sub((-i) as usize)
                    } else {
                        None
                    }
                })
                .collect();
            if idxs.len() >= 3 {
                face_count += 1;
                for k in 1..(idxs.len() - 1) {
                    if triangles.len() < 2000 {
                        if let (Some(&a), Some(&b), Some(&c)) =
                            (verts.get(idxs[0]), verts.get(idxs[k]), verts.get(idxs[k + 1]))
                        {
                            triangles.push([a, b, c]);
                        }
                    }
                }
            }
        }
    }

    Ok(Model3dSummary {
        format_label: "Wavefront OBJ (.obj)".to_string(),
        vertex_count: verts.len(),
        face_count,
        min_xyz,
        max_xyz,
        object_names,
        triangles,
        base_color: None,
    })
}

fn parse_glb(data: &[u8]) -> Result<Model3dSummary, Error> {
    let mut object_names = Vec::new();
    let mut vertex_count = 0usize;
    let mut face_count = 0usize;
    let mut min_xyz = [0.0; 3];
    let mut max_xyz = [0.0; 3];

    if data.len() >= 20 {
        let chunk_len = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let chunk_type = &data[16..20];
        if chunk_type == b"JSON" && 20 + chunk_len <= data.len() {
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&data[20..20 + chunk_len]) {
                if let Some(nodes) = val.get("nodes").and_then(|v| v.as_array()) {
                    for n in nodes.iter().take(30) {
                        if let Some(name) = n.get("name").and_then(|v| v.as_str()) {
                            object_names.push(name.to_string());
                        }
                    }
                }
                if let Some(meshes) = val.get("meshes").and_then(|v| v.as_array()) {
                    for m in meshes.iter().take(30) {
                        if let Some(name) = m.get("name").and_then(|v| v.as_str()) {
                            let s = name.to_string();
                            if !object_names.contains(&s) {
                                object_names.push(s);
                            }
                        }
                    }
                }
                if let Some(accessors) = val.get("accessors").and_then(|v| v.as_array()) {
                    for acc in accessors {
                        let ty = acc.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        let cnt = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        if ty == "VEC3" {
                            vertex_count = vertex_count.max(cnt);
                            if let (Some(mn), Some(mx)) = (
                                acc.get("min").and_then(|v| v.as_array()),
                                acc.get("max").and_then(|v| v.as_array()),
                            ) {
                                if mn.len() >= 3 && mx.len() >= 3 {
                                    for k in 0..3 {
                                        min_xyz[k] = mn[k].as_f64().unwrap_or(0.0);
                                        max_xyz[k] = mx[k].as_f64().unwrap_or(0.0);
                                    }
                                }
                            }
                        } else if ty == "SCALAR" {
                            face_count += cnt / 3;
                        }
                    }
                }
                let mut triangles = Vec::new();
                // Locate optional BIN chunk (0x004E4942)
                let bin_offset = 20 + ((chunk_len + 3) & !3);
                let bin_data = if bin_offset + 8 <= data.len() {
                    let bin_len =
                        u32::from_le_bytes(data[bin_offset..bin_offset + 4].try_into().unwrap()) as usize;
                    let bin_type = &data[bin_offset + 4..bin_offset + 8];
                    if bin_type == b"BIN\0" && bin_offset + 8 + bin_len <= data.len() {
                        Some(&data[bin_offset + 8..bin_offset + 8 + bin_len])
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let (Some(bin), Some(meshes), Some(accessors), Some(buffer_views)) = (
                    bin_data,
                    val.get("meshes").and_then(|v| v.as_array()),
                    val.get("accessors").and_then(|v| v.as_array()),
                    val.get("bufferViews").and_then(|v| v.as_array()),
                ) {
                    const MAX_GLB_TRIANGLES: usize = 4000;
                    for mesh in meshes {
                        if triangles.len() >= MAX_GLB_TRIANGLES {
                            break;
                        }
                        let Some(prims) = mesh.get("primitives").and_then(|v| v.as_array()) else {
                            continue;
                        };
                        for prim in prims {
                            if triangles.len() >= MAX_GLB_TRIANGLES {
                                break;
                            }
                            let Some(pos_idx) = prim
                                .get("attributes")
                                .and_then(|a| a.get("POSITION"))
                                .and_then(|v| v.as_u64())
                                .map(|u| u as usize)
                            else {
                                continue;
                            };
                            let Some(pos_acc) = accessors.get(pos_idx) else {
                                continue;
                            };
                            let Some(pos_bv_idx) = pos_acc.get("bufferView").and_then(|v| v.as_u64()).map(|u| u as usize) else {
                                continue;
                            };
                            let Some(pos_bv) = buffer_views.get(pos_bv_idx) else {
                                continue;
                            };
                            let pos_count = pos_acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                            let pos_comp = pos_acc.get("componentType").and_then(|v| v.as_u64()).unwrap_or(0);
                            if pos_comp != 5126 || pos_count == 0 {
                                continue;
                            }
                            let pos_off = pos_bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
                                + pos_acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                            let pos_stride = pos_bv.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(12) as usize;
                            let mut verts = Vec::with_capacity(pos_count.min(20000));
                            for i in 0..pos_count.min(20000) {
                                let o = pos_off + i * pos_stride;
                                if o + 12 > bin.len() {
                                    break;
                                }
                                let x = f32::from_le_bytes(bin[o..o + 4].try_into().unwrap()) as f64;
                                let y = f32::from_le_bytes(bin[o + 4..o + 8].try_into().unwrap()) as f64;
                                let z = f32::from_le_bytes(bin[o + 8..o + 12].try_into().unwrap()) as f64;
                                verts.push([x, y, z]);
                            }
                            if let Some(idx_acc_idx) = prim.get("indices").and_then(|v| v.as_u64()).map(|u| u as usize) {
                                if let Some(idx_acc) = accessors.get(idx_acc_idx)
                                    && let Some(idx_bv_idx) = idx_acc.get("bufferView").and_then(|v| v.as_u64()).map(|u| u as usize)
                                    && let Some(idx_bv) = buffer_views.get(idx_bv_idx)
                                {
                                    let idx_count = idx_acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                                    let idx_comp = idx_acc.get("componentType").and_then(|v| v.as_u64()).unwrap_or(0);
                                    let idx_off = idx_bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize
                                        + idx_acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                                    let read_idx = |k: usize| -> Option<usize> {
                                        match idx_comp {
                                            5123 => {
                                                let o = idx_off + k * 2;
                                                (o + 2 <= bin.len()).then(|| u16::from_le_bytes(bin[o..o + 2].try_into().unwrap()) as usize)
                                            }
                                            5125 => {
                                                let o = idx_off + k * 4;
                                                (o + 4 <= bin.len()).then(|| u32::from_le_bytes(bin[o..o + 4].try_into().unwrap()) as usize)
                                            }
                                            _ => None,
                                        }
                                    };
                                    let tri_total = idx_count / 3;
                                    let step = (tri_total / MAX_GLB_TRIANGLES).max(1);
                                    for t in (0..tri_total).step_by(step) {
                                        if triangles.len() >= MAX_GLB_TRIANGLES {
                                            break;
                                        }
                                        if let (Some(i0), Some(i1), Some(i2)) = (read_idx(t * 3), read_idx(t * 3 + 1), read_idx(t * 3 + 2))
                                            && let (Some(&v0), Some(&v1), Some(&v2)) = (verts.get(i0), verts.get(i1), verts.get(i2))
                                        {
                                            triangles.push([v0, v1, v2]);
                                        }
                                    }
                                }
                            } else {
                                let tri_total = verts.len() / 3;
                                let step = (tri_total / MAX_GLB_TRIANGLES).max(1);
                                for t in (0..tri_total).step_by(step) {
                                    if triangles.len() >= MAX_GLB_TRIANGLES {
                                        break;
                                    }
                                    triangles.push([verts[t * 3], verts[t * 3 + 1], verts[t * 3 + 2]]);
                                }
                            }
                        }
                    }
                }

                let base_color = val
                    .get("materials")
                    .and_then(|v| v.as_array())
                    .and_then(|mats| mats.first())
                    .and_then(|m| m.get("pbrMetallicRoughness"))
                    .and_then(|p| p.get("baseColorFactor"))
                    .and_then(|v| v.as_array())
                    .and_then(|arr| {
                        if arr.len() >= 3 {
                            let r = (arr[0].as_f64().unwrap_or(0.8).clamp(0.0, 1.0) * 255.0).round() as u8;
                            let g = (arr[1].as_f64().unwrap_or(0.8).clamp(0.0, 1.0) * 255.0).round() as u8;
                            let b = (arr[2].as_f64().unwrap_or(0.8).clamp(0.0, 1.0) * 255.0).round() as u8;
                            Some([r, g, b])
                        } else {
                            None
                        }
                    });

                return Ok(Model3dSummary {
                    format_label: "glTF 2.0 Binary (.glb)".to_string(),
                    vertex_count,
                    face_count,
                    min_xyz,
                    max_xyz,
                    object_names,
                    triangles,
                    base_color,
                });
            }
        }
    }

    Ok(Model3dSummary {
        format_label: "glTF 2.0 Binary (.glb)".to_string(),
        vertex_count,
        face_count,
        min_xyz,
        max_xyz,
        object_names,
        triangles: Vec::new(),
        base_color: None,
    })
}

/// Inspects a 3D model file (`.stl`, `.obj`, `.glb`).
pub fn inspect_model3d(data: &[u8]) -> Result<Model3dSummary, Error> {
    if is_glb(data) {
        parse_glb(data)
    } else if is_ascii_stl(data) {
        parse_ascii_stl(data)
    } else if is_binary_stl(data) {
        parse_binary_stl(data)
    } else if is_obj(data) {
        parse_obj(data)
    } else {
        Err(Error::new("Unsupported 3D model format"))
    }
}

fn iso_proj(p: [f64; 3]) -> (f64, f64) {
    ((p[0] - p[1]) * 0.8660254, (p[0] + p[1]) * 0.5 - p[2])
}

fn render_mesh_panel<F>(
    out: &mut String,
    tris: &[[[f64; 3]; 3]],
    base_color: Option<[u8; 3]>,
    label: &str,
    px: f64,
    py: f64,
    pw: f64,
    ph: f64,
    proj: F,
) where
    F: Fn([f64; 3]) -> (f64, f64),
{
    out.push_str(&format!(
        "<rect x=\"{px:.1}\" y=\"{py:.1}\" width=\"{pw:.1}\" height=\"{ph:.1}\" rx=\"6\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>\n\
         <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\" fill=\"#334155\">{label}</text>\n",
        px + 10.0,
        py + 18.0
    ));

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for tri in tris {
        for &p in tri {
            let (ix, iy) = proj(p);
            min_x = min_x.min(ix);
            min_y = min_y.min(iy);
            max_x = max_x.max(ix);
            max_y = max_y.max(iy);
        }
    }
    let dx = (max_x - min_x).max(1e-6);
    let dy = (max_y - min_y).max(1e-6);
    let inner_top = py + 24.0;
    let inner_h = ph - 34.0;
    let inner_w = pw - 24.0;
    let scale = (inner_w / dx).min(inner_h / dy);
    let ox = px + 12.0 + (inner_w - dx * scale) * 0.5;
    let oy = inner_top + (inner_h - dy * scale) * 0.5;

    for tri in tris {
        let mut pts = String::new();
        for (i, &p) in tri.iter().enumerate() {
            let (ix, iy) = proj(p);
            let sx = (ix - min_x) * scale + ox;
            let sy = (iy - min_y) * scale + oy;
            if i > 0 {
                pts.push(' ');
            }
            pts.push_str(&format!("{sx:.1},{sy:.1}"));
        }
        let ux = tri[1][0] - tri[0][0];
        let uy = tri[1][1] - tri[0][1];
        let uz = tri[1][2] - tri[0][2];
        let vx = tri[2][0] - tri[0][0];
        let vy = tri[2][1] - tri[0][1];
        let vz = tri[2][2] - tri[0][2];
        let nx = uy * vz - uz * vy;
        let ny = uz * vx - ux * vz;
        let nz = ux * vy - uy * vx;
        let len = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-9);
        let light = ((nx * 0.4 + ny * 0.3 + nz * 0.85) / len).abs().clamp(0.2, 1.0);
        let fill = if let Some([br, bg, bb]) = base_color {
            let f = 0.45 + 0.55 * light;
            format!(
                "#{:02x}{:02x}{:02x}",
                (br as f64 * f).round() as u8,
                (bg as f64 * f).round() as u8,
                (bb as f64 * f).round() as u8
            )
        } else {
            let shade = (110.0 + light * 120.0) as u8;
            format!("#{shade:02x}{:02x}{:02x}", shade.saturating_add(10), 245u8)
        };
        out.push_str(&format!(
            "<polygon points=\"{pts}\" fill=\"{fill}\" fill-opacity=\"0.85\" stroke=\"#334155\" stroke-width=\"0.55\"/>\n"
        ));
    }
}

/// Renders a 2x2 Quad-View (Top, 3D Isometric, Front, Side) engineering SVG preview.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    const MAX_SVG_TRIANGLES: usize = 1200;
    let s = inspect_model3d(data)?;
    let finite_tris: Vec<[[f64; 3]; 3]> = s
        .triangles
        .iter()
        .copied()
        .filter(|tri| tri.iter().all(|p| p.iter().all(|v| v.is_finite())))
        .collect();
    if finite_tris.is_empty() {
        return Ok(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string(),
        );
    }

    let step = (finite_tris.len() / MAX_SVG_TRIANGLES).max(1);
    let mut sorted: Vec<[[f64; 3]; 3]> = finite_tris
        .into_iter()
        .step_by(step)
        .take(MAX_SVG_TRIANGLES)
        .collect();
    sorted.sort_by(|a, b| {
        let da = (a[0][0] + a[0][1] + a[1][0] + a[1][1] + a[2][0] + a[2][1]) / 6.0
            + (a[0][2] + a[1][2] + a[2][2]) / 3.0;
        let db = (b[0][0] + b[0][1] + b[1][0] + b[1][1] + b[2][0] + b[2][1]) / 6.0
            + (b[0][2] + b[1][2] + b[2][2]) / 3.0;
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    });

    let vw = 900.0;
    let vh = 640.0;
    let dim_text = if s.min_xyz[0].is_finite() {
        format!(
            " | 寸法 {:.2} × {:.2} × {:.2}",
            s.max_xyz[0] - s.min_xyz[0],
            s.max_xyz[1] - s.min_xyz[1],
            s.max_xyz[2] - s.min_xyz[2]
        )
    } else {
        String::new()
    };

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#f1f5f9\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"36\" fill=\"#0f172a\"/>\n\
         <text x=\"14\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[3D Mesh] {} ({} 面 / {} 頂点{})</text>\n",
        s.format_label,
        s.face_count,
        s.vertex_count,
        dim_text
    );

    let pw = 426.0;
    let ph = 282.0;
    render_mesh_panel(&mut out, &sorted, s.base_color, "上面図 (Top XY)", 16.0, 48.0, pw, ph, |p| (p[0], -p[1]));
    render_mesh_panel(&mut out, &sorted, s.base_color, "アイソメ図 (3D Isometric)", 458.0, 48.0, pw, ph, iso_proj);
    render_mesh_panel(&mut out, &sorted, s.base_color, "正面図 (Front XZ)", 16.0, 342.0, pw, ph, |p| (p[0], -p[2]));
    render_mesh_panel(&mut out, &sorted, s.base_color, "側面図 (Side YZ)", 458.0, 342.0, pw, ph, |p| (p[1], -p[2]));

    out.push_str("</svg>\n");
    Ok(out)
}

/// Renders a 3D model summary as Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let s = inspect_model3d(data)?;
    let mut out = format!("# {}\n\n", s.format_label);
    out.push_str("## 3D メッシュ概要\n\n");
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    out.push_str(&format!("| 形式 | {} |\n", s.format_label));
    out.push_str(&format!("| 頂点数 | {} |\n", s.vertex_count));
    out.push_str(&format!("| 面（ポリゴン）数 | {} |\n", s.face_count));
    if s.min_xyz[0].is_finite() {
        out.push_str(&format!(
            "| 寸法 (X × Y × Z) | {:.3} × {:.3} × {:.3} |\n",
            s.max_xyz[0] - s.min_xyz[0],
            s.max_xyz[1] - s.min_xyz[1],
            s.max_xyz[2] - s.min_xyz[2]
        ));
    }
    out.push('\n');

    if !s.object_names.is_empty() {
        out.push_str("## オブジェクト / グループ名\n\n");
        for name in &s.object_names {
            out.push_str(&format!("- `{name}`\n"));
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_obj_and_ascii_stl_to_isometric_svg() {
        let obj = "o Cube\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 1\nf 1 2 3\nf 1 3 4\n";
        assert!(is_model3d(obj.as_bytes()));
        let s = inspect_model3d(obj.as_bytes()).expect("inspect obj");
        assert_eq!(s.vertex_count, 4);
        assert_eq!(s.face_count, 2);
        let svg = to_svg(obj.as_bytes()).expect("obj svg");
        assert!(svg.contains("<polygon"));
        assert!(svg.contains("[3D Mesh]"));

        let stl = "solid tri\n  facet normal 0 0 1\n    outer loop\n      vertex 0 0 0\n      vertex 1 0 0\n      vertex 0 1 0\n    endloop\n  endfacet\nendsolid tri\n";
        assert!(is_model3d(stl.as_bytes()));
        let md = to_markdown(stl.as_bytes()).expect("stl md");
        assert!(md.contains("ASCII STL"));
    }

    #[test]
    fn parses_binary_glb_json_chunk() {
        let json_str = r#"{"asset":{"version":"2.0"},"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":6}],"meshes":[{"name":"Bracket","primitives":[{"attributes":{"POSITION":0},"indices":1}]}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}]}"#;
        let mut json_bytes = json_str.as_bytes().to_vec();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let mut bin_bytes = Vec::new();
        for f in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin_bytes.extend_from_slice(&f.to_le_bytes());
        }
        for idx in [0u16, 1, 2] {
            bin_bytes.extend_from_slice(&idx.to_le_bytes());
        }
        while bin_bytes.len() % 4 != 0 {
            bin_bytes.push(0);
        }
        let total_len = (12 + 8 + json_bytes.len() + 8 + bin_bytes.len()) as u32;
        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&total_len.to_le_bytes());
        glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes()); // JSON
        glb.extend_from_slice(&json_bytes);
        glb.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin_bytes);

        assert!(is_model3d(&glb));
        let s = inspect_model3d(&glb).expect("inspect glb");
        assert!(s.format_label.contains("glTF"));
        assert_eq!(s.vertex_count, 3);
        assert_eq!(s.face_count, 1);
        assert!(s.object_names.iter().any(|n| n == "Bracket"));
        assert_eq!(s.triangles.len(), 1);
        let svg = to_svg(&glb).expect("glb svg");
        assert!(svg.contains("<polygon"));
    }
}
