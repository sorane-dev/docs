//! BIM/CIM IFC (ISO 10303-21 STEP Physical File) inspector, 2D plan SVG renderer, and Markdown exporter.

use std::collections::{BTreeMap, HashMap};

use crate::Error;

mod building;
mod native_mesh;
pub use native_mesh::{NativeIfcMesh, read_native_ifc_mesh};
pub use building::{IfcBuildingMetadata, IfcStoreyMetadata, extract_ifc_building_metadata};

/// Extracted property set summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfcPropertySetSummary {
    pub name: String,
    pub properties: Vec<(String, String)>,
}

/// Summary of an IFC (ISO 10303-21) BIM/CIM model.
#[derive(Debug, Clone, PartialEq)]
pub struct IfcSummary {
    pub schema: String,
    pub description: String,
    pub file_name: String,
    pub timestamp: String,
    pub authors: Vec<String>,
    pub organizations: Vec<String>,
    pub originating_system: String,
    pub total_entities: usize,
    pub projects: Vec<String>,
    pub sites: Vec<String>,
    pub buildings: Vec<String>,
    pub storeys: Vec<(String, Option<f64>)>,
    pub storey_elements: Vec<(String, BTreeMap<String, usize>)>,
    pub property_sets: Vec<IfcPropertySetSummary>,
    pub entity_counts: Vec<(String, usize)>,
}

#[derive(Debug, Clone)]
struct PlanShape {
    kind: String,
    points: Vec<(f64, f64)>,
    closed: bool,
    label: Option<String>,
    storey: Option<String>,
    z_base: f64,
    height: f64,
}

/// Returns true when `data` looks like an IFC STEP Physical File (`ISO-10303-21;`).
pub fn is_ifc(data: &[u8]) -> bool {
    let head_len = data.len().min(4096);
    let head = String::from_utf8_lossy(&data[..head_len]);
    let upper = head.to_ascii_uppercase();
    upper.contains("ISO-10303-21;")
        && (upper.contains("'IFC")
            || upper.contains("IFC2X3")
            || upper.contains("IFC4")
            || upper.contains("IFCPROJECT"))
}

struct ParsedStep {
    summary: IfcSummary,
    entities: HashMap<u64, (String, String)>,
    elem_to_storey: HashMap<u64, (String, f64)>,
}

fn parse_step(data: &[u8]) -> Result<ParsedStep, Error> {
    if !is_ifc(data) {
        return Err(Error::new("Not an IFC STEP Physical File"));
    }

    let text = String::from_utf8_lossy(data);
    let mut summary = IfcSummary {
        schema: String::new(),
        description: String::new(),
        file_name: String::new(),
        timestamp: String::new(),
        authors: Vec::new(),
        organizations: Vec::new(),
        originating_system: String::new(),
        total_entities: 0,
        projects: Vec::new(),
        sites: Vec::new(),
        buildings: Vec::new(),
        storeys: Vec::new(),
        storey_elements: Vec::new(),
        property_sets: Vec::new(),
        entity_counts: Vec::new(),
    };

    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut entities: HashMap<u64, (String, String)> = HashMap::new();
    let mut storey_ids: Vec<(u64, String)> = Vec::new();
    let mut rel_contained: Vec<(u64, Vec<u64>)> = Vec::new();
    let mut pset_ids: Vec<u64> = Vec::new();
    let mut in_data = false;

    for raw_stmt in split_step_statements(&text) {
        let stmt = raw_stmt.trim();
        if stmt.is_empty() {
            continue;
        }
        let upper = stmt.to_ascii_uppercase();
        if upper == "DATA" {
            in_data = true;
            continue;
        }
        if upper == "ENDSEC"
            || upper == "HEADER"
            || upper.starts_with("ISO-10303-21")
            || upper.starts_with("END-ISO-10303-21")
        {
            if upper == "ENDSEC" {
                in_data = false;
            }
            continue;
        }

        if !in_data {
            if let Some(args_str) = extract_call_args(stmt, "FILE_DESCRIPTION") {
                let args = split_top_level_args(args_str);
                if let Some(first) = args.first() {
                    let items = extract_string_list(first);
                    if !items.is_empty() {
                        summary.description = items.join(", ");
                    }
                }
            } else if let Some(args_str) = extract_call_args(stmt, "FILE_SCHEMA") {
                let args = split_top_level_args(args_str);
                if let Some(first) = args.first() {
                    let items = extract_string_list(first);
                    if !items.is_empty() {
                        summary.schema = items.join(", ");
                    }
                }
            } else if let Some(args_str) = extract_call_args(stmt, "FILE_NAME") {
                let args = split_top_level_args(args_str);
                if let Some(s) = args.first().and_then(|a| parse_step_string(a)) {
                    summary.file_name = s;
                }
                if let Some(s) = args.get(1).and_then(|a| parse_step_string(a)) {
                    summary.timestamp = s;
                }
                if let Some(a) = args.get(2) {
                    summary.authors = extract_string_list(a);
                }
                if let Some(a) = args.get(3) {
                    summary.organizations = extract_string_list(a);
                }
                if let Some(s) = args.get(5).and_then(|a| parse_step_string(a)) {
                    summary.originating_system = s;
                }
            }
            continue;
        }

        // DATA section: `#123 = IFCTYPE(...);`
        if let Some((id, entity_name, args_str)) = parse_entity_instance(stmt) {
            summary.total_entities += 1;
            *counts.entry(entity_name.clone()).or_insert(0) += 1;

            match entity_name.as_str() {
                "IFCPROJECT" => {
                    let args = split_top_level_args(args_str);
                    if let Some(name) = args.get(2).and_then(|a| parse_step_string(a)) {
                        if !name.is_empty() {
                            summary.projects.push(name);
                        }
                    }
                }
                "IFCSITE" => {
                    let args = split_top_level_args(args_str);
                    if let Some(name) = args.get(2).and_then(|a| parse_step_string(a)) {
                        if !name.is_empty() {
                            summary.sites.push(name);
                        }
                    }
                }
                "IFCBUILDING" => {
                    let args = split_top_level_args(args_str);
                    if let Some(name) = args.get(2).and_then(|a| parse_step_string(a)) {
                        if !name.is_empty() {
                            summary.buildings.push(name);
                        }
                    }
                }
                "IFCBUILDINGSTOREY" => {
                    let args = split_top_level_args(args_str);
                    let name = args
                        .get(2)
                        .and_then(|a| parse_step_string(a))
                        .filter(|s| !s.is_empty())
                        .or_else(|| args.get(7).and_then(|a| parse_step_string(a)))
                        .unwrap_or_else(|| "(名称なし)".to_string());
                    let elevation = args.get(9).and_then(|a| a.trim().parse::<f64>().ok());
                    summary.storeys.push((name.clone(), elevation));
                    storey_ids.push((id, name));
                }
                "IFCRELCONTAINEDINSPATIALSTRUCTURE" => {
                    let args = split_top_level_args(args_str);
                    if let (Some(elems), Some(structure)) =
                        (args.get(4).map(|a| parse_ref_list(a)), args.get(5).and_then(|a| parse_ref(a)))
                    {
                        rel_contained.push((structure, elems));
                    }
                }
                "IFCPROPERTYSET" => {
                    pset_ids.push(id);
                }
                _ => {}
            }

            entities.insert(id, (entity_name, args_str.to_string()));
        }
    }

    // Build per-storey element breakdown and element -> (storey_name, elevation) map
    let mut storey_info: HashMap<u64, (String, f64)> = HashMap::new();
    for (idx, (sid, sname)) in storey_ids.iter().enumerate() {
        let elev = summary
            .storeys
            .get(idx)
            .and_then(|(_, e)| *e)
            .unwrap_or(idx as f64 * 3.5);
        storey_info.insert(*sid, (sname.clone(), elev));
    }

    let mut storey_map: HashMap<u64, BTreeMap<String, usize>> = HashMap::new();
    let mut elem_to_storey: HashMap<u64, (String, f64)> = HashMap::new();
    for (structure_id, elem_ids) in rel_contained {
        let entry = storey_map.entry(structure_id).or_default();
        let s_meta = storey_info.get(&structure_id).cloned();
        for eid in elem_ids {
            if let Some((ename, _)) = entities.get(&eid) {
                *entry.entry(ename.clone()).or_insert(0) += 1;
            }
            if let Some((sname, elev)) = &s_meta {
                elem_to_storey.insert(eid, (sname.clone(), *elev));
            }
        }
    }
    for (sid, sname) in storey_ids {
        if let Some(elem_counts) = storey_map.remove(&sid) {
            if !elem_counts.is_empty() {
                summary.storey_elements.push((sname, elem_counts));
            }
        }
    }

    // Extract PropertySets (up to 20 non-empty sets)
    for pid in pset_ids {
        if summary.property_sets.len() >= 20 {
            break;
        }
        if let Some(set) = property_set(&entities, pid) {
            summary.property_sets.push(set);
        }
    }

    let mut entity_counts: Vec<(String, usize)> = counts.into_iter().collect();
    entity_counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    summary.entity_counts = entity_counts;

    Ok(ParsedStep {
        summary,
        entities,
        elem_to_storey,
    })
}

fn property_set(entities: &HashMap<u64, (String, String)>, id: u64) -> Option<IfcPropertySetSummary> {
    let (kind, args) = entities.get(&id)?;
    if kind != "IFCPROPERTYSET" {
        return None;
    }
    let args = split_top_level_args(args);
    let name = args.get(2).and_then(|arg| parse_step_string(arg))
        .unwrap_or_else(|| format!("PropertySet #{id}"));
    let mut properties = Vec::new();
    for id in parse_ref_list(args.get(4)?) {
        let Some((kind, args)) = entities.get(&id) else { continue };
        if kind != "IFCPROPERTYSINGLEVALUE" {
            continue;
        }
        let args = split_top_level_args(args);
        if let [key, _, value, ..] = args.as_slice()
            && let Some(key) = parse_step_string(key)
        {
            let value = format_step_typed_value(value);
            if !value.is_empty() {
                properties.push((key, value));
            }
        }
    }
    (!properties.is_empty()).then_some(IfcPropertySetSummary { name, properties })
}

/// Inspects an IFC STEP file and extracts header metadata, spatial hierarchy, property sets, and entity counts.
pub fn inspect_ifc(data: &[u8]) -> Result<IfcSummary, Error> {
    Ok(parse_step(data)?.summary)
}

#[derive(Debug, Clone, Copy)]
struct Transform2D {
    ox: f64,
    oy: f64,
    ux: f64,
    uy: f64,
}

impl Transform2D {
    fn identity() -> Self {
        Self {
            ox: 0.0,
            oy: 0.0,
            ux: 1.0,
            uy: 0.0,
        }
    }

    fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let vx = -self.uy;
        let vy = self.ux;
        (self.ox + x * self.ux + y * vx, self.oy + x * self.uy + y * vy)
    }

    fn compose(&self, local: &Transform2D) -> Transform2D {
        let (ox, oy) = self.apply(local.ox, local.oy);
        let vx = -self.uy;
        let vy = self.ux;
        let ux = local.ux * self.ux + local.uy * vx;
        let uy = local.ux * self.uy + local.uy * vy;
        Transform2D { ox, oy, ux, uy }
    }
}

fn resolve_point_2d(entities: &HashMap<u64, (String, String)>, id: u64) -> Option<(f64, f64)> {
    let (kind, args_str) = entities.get(&id)?;
    if kind != "IFCCARTESIANPOINT" {
        return None;
    }
    let args = split_top_level_args(args_str);
    let coords = parse_f64_list(args.first()?);
    if coords.len() >= 2 {
        Some((coords[0], coords[1]))
    } else {
        None
    }
}

fn resolve_dir_2d(entities: &HashMap<u64, (String, String)>, id: u64) -> Option<(f64, f64)> {
    let (kind, args_str) = entities.get(&id)?;
    if kind != "IFCDIRECTION" {
        return None;
    }
    let args = split_top_level_args(args_str);
    let coords = parse_f64_list(args.first()?);
    if coords.len() >= 2 {
        let len = (coords[0] * coords[0] + coords[1] * coords[1]).sqrt();
        if len > 1e-9 {
            return Some((coords[0] / len, coords[1] / len));
        }
    }
    None
}

fn resolve_axis2_placement(entities: &HashMap<u64, (String, String)>, id: u64) -> Transform2D {
    let Some((kind, args_str)) = entities.get(&id) else {
        return Transform2D::identity();
    };
    let args = split_top_level_args(args_str);
    match kind.as_str() {
        "IFCAXIS2PLACEMENT3D" => {
            let (ox, oy) = args
                .first()
                .and_then(|a| parse_ref(a))
                .and_then(|pid| resolve_point_2d(entities, pid))
                .unwrap_or((0.0, 0.0));
            let (ux, uy) = args
                .get(2)
                .and_then(|a| parse_ref(a))
                .and_then(|did| resolve_dir_2d(entities, did))
                .unwrap_or((1.0, 0.0));
            Transform2D { ox, oy, ux, uy }
        }
        "IFCAXIS2PLACEMENT2D" => {
            let (ox, oy) = args
                .first()
                .and_then(|a| parse_ref(a))
                .and_then(|pid| resolve_point_2d(entities, pid))
                .unwrap_or((0.0, 0.0));
            let (ux, uy) = args
                .get(1)
                .and_then(|a| parse_ref(a))
                .and_then(|did| resolve_dir_2d(entities, did))
                .unwrap_or((1.0, 0.0));
            Transform2D { ox, oy, ux, uy }
        }
        _ => Transform2D::identity(),
    }
}

fn resolve_local_placement(
    entities: &HashMap<u64, (String, String)>,
    id: u64,
    depth: usize,
) -> Transform2D {
    if depth > 16 {
        return Transform2D::identity();
    }
    let Some((kind, args_str)) = entities.get(&id) else {
        return Transform2D::identity();
    };
    if kind != "IFCLOCALPLACEMENT" {
        return Transform2D::identity();
    }
    let args = split_top_level_args(args_str);
    let parent = args
        .first()
        .and_then(|a| parse_ref(a))
        .map(|pid| resolve_local_placement(entities, pid, depth + 1))
        .unwrap_or_else(Transform2D::identity);
    let rel = args
        .get(1)
        .and_then(|a| parse_ref(a))
        .map(|aid| resolve_axis2_placement(entities, aid))
        .unwrap_or_else(Transform2D::identity);
    parent.compose(&rel)
}

fn extract_polyline_points(entities: &HashMap<u64, (String, String)>, id: u64) -> Vec<(f64, f64)> {
    let Some((kind, args_str)) = entities.get(&id) else {
        return Vec::new();
    };
    if kind != "IFCPOLYLINE" {
        return Vec::new();
    }
    let args = split_top_level_args(args_str);
    let Some(pt_refs) = args.first().map(|a| parse_ref_list(a)) else {
        return Vec::new();
    };
    pt_refs
        .into_iter()
        .filter_map(|pid| resolve_point_2d(entities, pid))
        .collect()
}

fn extract_profile_points(
    entities: &HashMap<u64, (String, String)>,
    id: u64,
) -> (Vec<(f64, f64)>, bool) {
    let Some((kind, args_str)) = entities.get(&id) else {
        return (Vec::new(), false);
    };
    let args = split_top_level_args(args_str);
    match kind.as_str() {
        "IFCRECTANGLEPROFILEDEF" => {
            let pos = args
                .get(2)
                .and_then(|a| parse_ref(a))
                .map(|aid| resolve_axis2_placement(entities, aid))
                .unwrap_or_else(Transform2D::identity);
            let x_dim = args.get(3).and_then(|a| a.trim().parse::<f64>().ok()).unwrap_or(0.0);
            let y_dim = args.get(4).and_then(|a| a.trim().parse::<f64>().ok()).unwrap_or(0.0);
            if x_dim > 0.0 && y_dim > 0.0 {
                let hx = x_dim * 0.5;
                let hy = y_dim * 0.5;
                let pts = [(-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy)]
                    .into_iter()
                    .map(|(x, y)| pos.apply(x, y))
                    .collect();
                (pts, true)
            } else {
                (Vec::new(), false)
            }
        }
        "IFCARBITRARYCLOSEDPROFILEDEF" => {
            let pts = args
                .get(2)
                .and_then(|a| parse_ref(a))
                .map(|cid| extract_polyline_points(entities, cid))
                .unwrap_or_default();
            (pts, true)
        }
        _ => (Vec::new(), false),
    }
}

fn extract_plan_shapes(
    entities: &HashMap<u64, (String, String)>,
    elem_to_storey: &HashMap<u64, (String, f64)>,
) -> Vec<PlanShape> {
    let mut shapes = Vec::new();
    let product_kinds = [
        "IFCSLAB",
        "IFCROOF",
        "IFCWALL",
        "IFCWALLSTANDARDCASE",
        "IFCCOLUMN",
        "IFCBEAM",
        "IFCDOOR",
        "IFCWINDOW",
        "IFCSTAIR",
        "IFCFOOTING",
    ];

    for (eid, (kind, args_str)) in entities {
        if !product_kinds.contains(&kind.as_str()) {
            continue;
        }
        let (storey, z_base) = match elem_to_storey.get(eid) {
            Some((sn, elev)) => (Some(sn.clone()), *elev),
            None => (None, 0.0),
        };
        let args = split_top_level_args(args_str);
        let label = args.get(2).and_then(|a| parse_step_string(a));
        let placement = args
            .get(5)
            .and_then(|a| parse_ref(a))
            .map(|pid| resolve_local_placement(entities, pid, 0))
            .unwrap_or_else(Transform2D::identity);
        let Some(rep_id) = args.get(6).and_then(|a| parse_ref(a)) else {
            continue;
        };
        let Some((rep_kind, rep_args_str)) = entities.get(&rep_id) else {
            continue;
        };
        if rep_kind != "IFCPRODUCTDEFINITIONSHAPE" {
            continue;
        }
        let rep_args = split_top_level_args(rep_args_str);
        let rep_refs = rep_args.get(2).map(|a| parse_ref_list(a)).unwrap_or_default();
        for srep_id in rep_refs {
            let Some((skind, sargs_str)) = entities.get(&srep_id) else {
                continue;
            };
            if skind != "IFCSHAPEREPRESENTATION" {
                continue;
            }
            let sargs = split_top_level_args(sargs_str);
            let items = sargs.get(3).map(|a| parse_ref_list(a)).unwrap_or_default();
            for item_id in items {
                let Some((ikind, iargs_str)) = entities.get(&item_id) else {
                    continue;
                };
                let iargs = split_top_level_args(iargs_str);
                match ikind.as_str() {
                    "IFCEXTRUDEDAREASOLID" => {
                        let Some(prof_id) = iargs.first().and_then(|a| parse_ref(a)) else {
                            continue;
                        };
                        let local_pos = iargs
                            .get(1)
                            .and_then(|a| parse_ref(a))
                            .map(|aid| resolve_axis2_placement(entities, aid))
                            .unwrap_or_else(Transform2D::identity);
                        let depth = iargs
                            .get(3)
                            .and_then(|a| a.trim().parse::<f64>().ok())
                            .filter(|&d| d > 0.0)
                            .unwrap_or(2.8);
                        let (pts, closed) = extract_profile_points(entities, prof_id);
                        if pts.len() >= 2 {
                            let world_tf = placement.compose(&local_pos);
                            let world_pts = pts.into_iter().map(|(x, y)| world_tf.apply(x, y)).collect();
                            shapes.push(PlanShape {
                                kind: kind.clone(),
                                points: world_pts,
                                closed,
                                label: label.clone(),
                                storey: storey.clone(),
                                z_base,
                                height: depth,
                            });
                        }
                    }
                    "IFCPOLYLINE" => {
                        let pts = extract_polyline_points(entities, item_id);
                        if pts.len() >= 2 {
                            let world_pts = pts.into_iter().map(|(x, y)| placement.apply(x, y)).collect();
                            shapes.push(PlanShape {
                                kind: kind.clone(),
                                points: world_pts,
                                closed: false,
                                label: label.clone(),
                                storey: storey.clone(),
                                z_base,
                                height: 2.8,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    shapes
}

fn ifc_shape_style(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "IFCSLAB" | "IFCROOF" | "IFCFOOTING" => ("#e2e8f0", "#94a3b8"),
        "IFCWALL" | "IFCWALLSTANDARDCASE" => ("#334155", "#0f172a"),
        "IFCCOLUMN" => ("#ef4444", "#991b1b"),
        "IFCBEAM" => ("#fde68a", "#d97706"),
        "IFCDOOR" | "IFCWINDOW" => ("#93c5fd", "#2563eb"),
        _ => ("#cbd5e1", "#475569"),
    }
}

use crate::format_util::escape_xml;

fn iso_project(x: f64, y: f64, z: f64) -> (f64, f64) {
    ((x - y) * 0.8660254, (x + y) * 0.5 - z)
}

/// Renders storey-separated 2D floor plans and a 3D isometric projection SVG from IFC geometries.
pub fn to_svg(data: &[u8]) -> Result<String, Error> {
    let parsed = parse_step(data)?;
    let shapes = extract_plan_shapes(&parsed.entities, &parsed.elem_to_storey);
    if shapes.is_empty() {
        return Ok(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 600"></svg>"#.to_string(),
        );
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for s in &shapes {
        for &(x, y) in &s.points {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    let dx = (max_x - min_x).max(1e-6);
    let dy = (max_y - min_y).max(1e-6);

    // Group shapes by storey (ordered by z_base)
    let mut storey_groups: Vec<(String, f64, Vec<&PlanShape>)> = Vec::new();
    for s in &shapes {
        let key = s.storey.as_deref().unwrap_or("全体平面").to_string();
        if let Some(grp) = storey_groups.iter_mut().find(|g| g.0 == key) {
            grp.2.push(s);
        } else {
            storey_groups.push((key, s.z_base, vec![s]));
        }
    }
    storey_groups.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let storey_groups: Vec<_> = storey_groups.into_iter().take(6).collect();

    // Compute 3D isometric bounds
    let mut iso_min_x = f64::INFINITY;
    let mut iso_min_y = f64::INFINITY;
    let mut iso_max_x = f64::NEG_INFINITY;
    let mut iso_max_y = f64::NEG_INFINITY;
    for s in &shapes {
        for &(x, y) in &s.points {
            for z in [s.z_base, s.z_base + s.height] {
                let (ix, iy) = iso_project(x, y, z);
                iso_min_x = iso_min_x.min(ix);
                iso_min_y = iso_min_y.min(iy);
                iso_max_x = iso_max_x.max(ix);
                iso_max_y = iso_max_y.max(iy);
            }
        }
    }
    let iso_dx = (iso_max_x - iso_min_x).max(1e-6);
    let iso_dy = (iso_max_y - iso_min_y).max(1e-6);

    let cols = if storey_groups.len() > 1 { 2 } else { 1 };
    let rows = (storey_groups.len() + cols - 1) / cols;
    let card_w = if cols == 2 { 420.0 } else { 860.0 };
    let card_h = 250.0;
    let pad = 20.0;
    let header_h = 46.0;
    let iso_panel_h = 300.0;
    let footer_h = 44.0;
    let vw = (cols as f64 * card_w + (cols as f64 + 1.0) * pad).max(900.0);
    let plan_section_h = rows as f64 * (card_h + pad);
    let vh = header_h + plan_section_h + iso_panel_h + pad + footer_h;

    let title = parsed
        .summary
        .projects
        .first()
        .map(String::as_str)
        .unwrap_or("BIM/CIM IFC 2D/3D Plan");
    let schema = if parsed.summary.schema.is_empty() {
        "IFC"
    } else {
        &parsed.summary.schema
    };

    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {vw:.1} {vh:.1}\" width=\"{vw:.0}\" height=\"{vh:.0}\">\n\
         <rect width=\"100%\" height=\"100%\" fill=\"#f8fafc\"/>\n\
         <rect x=\"0\" y=\"0\" width=\"{vw:.1}\" height=\"36\" fill=\"#0f172a\"/>\n\
         <text x=\"14\" y=\"23\" font-family=\"sans-serif\" font-size=\"13\" font-weight=\"bold\" fill=\"#f8fafc\">[{schema}] {} ({} 部材 / {} 階)</text>\n",
        escape_xml(title),
        shapes.len(),
        storey_groups.len()
    );

    // 1. Storey-separated 2D plan cards
    let plan_scale = ((card_w - 32.0) / dx).min((card_h - 46.0) / dy);
    for (idx, (sname, elev, group_shapes)) in storey_groups.iter().enumerate() {
        let col = idx % cols;
        let row = idx / cols;
        let cx0 = pad + col as f64 * (card_w + pad);
        let cy0 = header_h + row as f64 * (card_h + pad);
        out.push_str(&format!(
            "<rect x=\"{cx0:.1}\" y=\"{cy0:.1}\" width=\"{card_w:.1}\" height=\"{card_h:.1}\" rx=\"6\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>\n\
             <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\" fill=\"#1e293b\">階別平面図: {} (標高 {elev:.2}m)</text>\n",
            cx0 + 12.0,
            cy0 + 18.0,
            escape_xml(sname)
        ));

        let draw_ox = cx0 + (card_w - dx * plan_scale) * 0.5;
        let draw_oy = cy0 + 28.0 + (card_h - 36.0 - dy * plan_scale) * 0.5;
        for pass in 0..2 {
            for s in group_shapes {
                let is_slab = matches!(s.kind.as_str(), "IFCSLAB" | "IFCROOF" | "IFCFOOTING");
                if (pass == 0 && !is_slab) || (pass == 1 && is_slab) {
                    continue;
                }
                let (fill, stroke) = ifc_shape_style(&s.kind);
                let pts: Vec<String> = s
                    .points
                    .iter()
                    .map(|&(x, y)| {
                        let sx = (x - min_x) * plan_scale + draw_ox;
                        let sy = (max_y - y) * plan_scale + draw_oy;
                        format!("{sx:.2},{sy:.2}")
                    })
                    .collect();
                if s.closed && s.points.len() >= 3 {
                    out.push_str(&format!(
                        "<polygon points=\"{}\" fill=\"{fill}\" fill-opacity=\"0.8\" stroke=\"{stroke}\" stroke-width=\"1.2\"/>\n",
                        pts.join(" ")
                    ));
                } else {
                    out.push_str(&format!(
                        "<polyline points=\"{}\" fill=\"none\" stroke=\"{stroke}\" stroke-width=\"2\"/>\n",
                        pts.join(" ")
                    ));
                }
                if let Some(label) = &s.label {
                    if !label.is_empty() && !is_slab && !s.points.is_empty() {
                        let mx: f64 = s.points.iter().map(|p| p.0).sum::<f64>() / s.points.len() as f64;
                        let my: f64 = s.points.iter().map(|p| p.1).sum::<f64>() / s.points.len() as f64;
                        let sx = (mx - min_x) * plan_scale + draw_ox;
                        let sy = (max_y - my) * plan_scale + draw_oy;
                        out.push_str(&format!(
                            "<text x=\"{sx:.1}\" y=\"{sy:.1}\" font-family=\"sans-serif\" font-size=\"9\" text-anchor=\"middle\" fill=\"#0f172a\">{}</text>\n",
                            escape_xml(label)
                        ));
                    }
                }
            }
        }
    }

    // 2. 3D Isometric projection panel
    let iso_y0 = header_h + plan_section_h;
    let iso_w = vw - pad * 2.0;
    out.push_str(&format!(
        "<rect x=\"{pad:.1}\" y=\"{iso_y0:.1}\" width=\"{iso_w:.1}\" height=\"{iso_panel_h:.1}\" rx=\"6\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>\n\
         <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" font-weight=\"bold\" fill=\"#1e293b\">簡易 3D アイソメトリック投影</text>\n",
        pad + 12.0,
        iso_y0 + 18.0
    ));
    let iso_scale = ((iso_w - 40.0) / iso_dx).min((iso_panel_h - 48.0) / iso_dy);
    let iso_ox = pad + (iso_w - iso_dx * iso_scale) * 0.5;
    let iso_oy = iso_y0 + 28.0 + (iso_panel_h - 38.0 - iso_dy * iso_scale) * 0.5;

    let mut iso_shapes: Vec<&PlanShape> = shapes.iter().collect();
    iso_shapes.sort_by(|a, b| {
        a.z_base
            .partial_cmp(&b.z_base)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    for s in iso_shapes {
        let (fill, stroke) = ifc_shape_style(&s.kind);
        let to_screen = |x: f64, y: f64, z: f64| -> (f64, f64) {
            let (ix, iy) = iso_project(x, y, z);
            (
                (ix - iso_min_x) * iso_scale + iso_ox,
                (iy - iso_min_y) * iso_scale + iso_oy,
            )
        };
        if s.closed && s.points.len() >= 3 {
            let z0 = s.z_base;
            let z1 = s.z_base + s.height;
            // Side faces
            for i in 0..s.points.len() {
                let (x1, y1) = s.points[i];
                let (x2, y2) = s.points[(i + 1) % s.points.len()];
                let p1 = to_screen(x1, y1, z0);
                let p2 = to_screen(x2, y2, z0);
                let p3 = to_screen(x2, y2, z1);
                let p4 = to_screen(x1, y1, z1);
                out.push_str(&format!(
                    "<polygon points=\"{:.1},{:.1} {:.1},{:.1} {:.1},{:.1} {:.1},{:.1}\" fill=\"{fill}\" fill-opacity=\"0.55\" stroke=\"{stroke}\" stroke-width=\"0.8\"/>\n",
                    p1.0, p1.1, p2.0, p2.1, p3.0, p3.1, p4.0, p4.1
                ));
            }
            // Top face
            let top_pts: Vec<String> = s
                .points
                .iter()
                .map(|&(x, y)| {
                    let (sx, sy) = to_screen(x, y, z1);
                    format!("{sx:.1},{sy:.1}")
                })
                .collect();
            out.push_str(&format!(
                "<polygon points=\"{}\" fill=\"{fill}\" fill-opacity=\"0.85\" stroke=\"{stroke}\" stroke-width=\"1\"/>\n",
                top_pts.join(" ")
            ));
        } else {
            let pts: Vec<String> = s
                .points
                .iter()
                .map(|&(x, y)| {
                    let (sx, sy) = to_screen(x, y, s.z_base);
                    format!("{sx:.1},{sy:.1}")
                })
                .collect();
            out.push_str(&format!(
                "<polyline points=\"{}\" fill=\"none\" stroke=\"{stroke}\" stroke-width=\"1.6\"/>\n",
                pts.join(" ")
            ));
        }
    }

    let ly = vh - 32.0;
    let legend_items = [
        ("#334155", "#0f172a", "壁(Wall)"),
        ("#ef4444", "#991b1b", "柱(Column)"),
        ("#fde68a", "#d97706", "梁(Beam)"),
        ("#e2e8f0", "#94a3b8", "スラブ(Slab)"),
        ("#93c5fd", "#2563eb", "開口(Door/Win)"),
    ];
    out.push_str(&format!(
        "<rect x=\"12\" y=\"{:.1}\" width=\"{:.1}\" height=\"24\" rx=\"4\" fill=\"#ffffff\" stroke=\"#cbd5e1\" stroke-width=\"1\"/>\n",
        ly - 4.0,
        vw - 24.0
    ));
    let mut lx = 20.0;
    for (fill, stroke, label) in legend_items {
        if lx + 92.0 > vw - 16.0 {
            break;
        }
        out.push_str(&format!(
            "<rect x=\"{lx:.1}\" y=\"{:.1}\" width=\"11\" height=\"11\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"1\"/>\n\
             <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"10\" fill=\"#334155\">{label}</text>\n",
            ly + 2.0,
            lx + 15.0,
            ly + 11.0
        ));
        lx += 96.0;
    }

    out.push_str("</svg>\n");
    Ok(out)
}

/// Renders an IFC STEP file as a structured Markdown summary.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let summary = inspect_ifc(data)?;
    let mut out = String::new();

    if let Some(proj) = summary.projects.first() {
        out.push_str(&format!("# BIM/CIM IFC: {proj}\n\n"));
    } else {
        out.push_str("# BIM/CIM IFC モデル概要\n\n");
    }

    out.push_str("## メタデータ\n\n");
    out.push_str("| 項目 | 内容 |\n| --- | --- |\n");
    if !summary.schema.is_empty() {
        out.push_str(&format!("| スキーマ | {} |\n", summary.schema));
    }
    if !summary.description.is_empty() {
        out.push_str(&format!("| 説明 | {} |\n", summary.description));
    }
    if !summary.file_name.is_empty() {
        out.push_str(&format!("| ファイル名 | {} |\n", summary.file_name));
    }
    if !summary.timestamp.is_empty() {
        out.push_str(&format!("| 作成日時 | {} |\n", summary.timestamp));
    }
    if !summary.authors.is_empty() {
        out.push_str(&format!("| 作成者 | {} |\n", summary.authors.join(", ")));
    }
    if !summary.organizations.is_empty() {
        out.push_str(&format!("| 組織 | {} |\n", summary.organizations.join(", ")));
    }
    if !summary.originating_system.is_empty() {
        out.push_str(&format!("| 生成システム | {} |\n", summary.originating_system));
    }
    out.push_str(&format!("| 総エンティティ数 | {} |\n\n", summary.total_entities));

    if !summary.projects.is_empty()
        || !summary.sites.is_empty()
        || !summary.buildings.is_empty()
        || !summary.storeys.is_empty()
    {
        out.push_str("## 空間階層\n\n");
        if !summary.projects.is_empty() {
            out.push_str(&format!("- **Project**: {}\n", summary.projects.join(", ")));
        }
        if !summary.sites.is_empty() {
            out.push_str(&format!("- **Site**: {}\n", summary.sites.join(", ")));
        }
        if !summary.buildings.is_empty() {
            out.push_str(&format!("- **Building**: {}\n", summary.buildings.join(", ")));
        }
        if !summary.storeys.is_empty() {
            out.push_str("- **Storeys**:\n");
            for (name, elev) in &summary.storeys {
                match elev {
                    Some(e) => out.push_str(&format!("  - {name} (標高: {e:.3})\n")),
                    None => out.push_str(&format!("  - {name}\n")),
                }
            }
        }
        out.push('\n');
    }

    if !summary.storey_elements.is_empty() {
        out.push_str("## 階別所属部材構成\n\n");
        for (storey, elems) in &summary.storey_elements {
            let parts: Vec<String> = elems.iter().map(|(k, v)| format!("`{k}`×{v}")).collect();
            out.push_str(&format!("- **{storey}**: {}\n", parts.join(", ")));
        }
        out.push('\n');
    }

    if !summary.property_sets.is_empty() {
        out.push_str("## PropertySet 設計属性\n\n");
        out.push_str("| PropertySet | 属性名 | 値 |\n| --- | --- | --- |\n");
        for pset in &summary.property_sets {
            for (k, v) in &pset.properties {
                out.push_str(&format!("| `{}` | {} | {} |\n", pset.name, k, v));
            }
        }
        out.push('\n');
    }

    if !summary.entity_counts.is_empty() {
        out.push_str("## 主要エンティティ内訳\n\n");
        out.push_str("| エンティティ種別 | 件数 |\n| --- | ---: |\n");
        for (kind, count) in summary.entity_counts.iter().take(30) {
            out.push_str(&format!("| `{kind}` | {count} |\n"));
        }
    }

    Ok(out)
}

pub(crate) fn split_step_statements(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_string = false;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\'' {
            current.push(ch);
            if in_string && chars.peek() == Some(&'\'') {
                current.push(chars.next().unwrap());
            } else {
                in_string = !in_string;
            }
        } else if ch == '/' && !in_string && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(comment) = chars.next() {
                if comment == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
            current.push(' ');
        } else if ch == ';' && !in_string {
            out.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

fn extract_call_args<'a>(stmt: &'a str, name: &str) -> Option<&'a str> {
    let trimmed = stmt.trim();
    let upper = trimmed.to_ascii_uppercase();
    if !upper.starts_with(name) {
        return None;
    }
    let rest = trimmed[name.len()..].trim_start();
    if rest.starts_with('(') && rest.ends_with(')') {
        Some(&rest[1..rest.len() - 1])
    } else {
        None
    }
}

fn parse_entity_instance(stmt: &str) -> Option<(u64, String, &str)> {
    let trimmed = stmt.trim();
    if !trimmed.starts_with('#') {
        return None;
    }
    let eq_pos = trimmed.find('=')?;
    let id = trimmed[1..eq_pos].trim().parse::<u64>().ok()?;
    let rhs = trimmed[eq_pos + 1..].trim();
    let open_paren = rhs.find('(')?;
    if !rhs.ends_with(')') {
        return None;
    }
    let entity_name = rhs[..open_paren].trim().to_ascii_uppercase();
    if entity_name.is_empty() {
        return None;
    }
    let args = &rhs[open_paren + 1..rhs.len() - 1];
    Some((id, entity_name, args))
}

pub(crate) fn parse_ref(arg: &str) -> Option<u64> {
    let t = arg.trim();
    t.strip_prefix('#')?.trim().parse::<u64>().ok()
}

pub(crate) fn parse_ref_list(arg: &str) -> Vec<u64> {
    let trimmed = arg.trim();
    let inner = if trimmed.starts_with('(') && trimmed.ends_with(')') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    inner.split(',').filter_map(parse_ref).collect()
}

pub(crate) fn parse_f64_list(arg: &str) -> Vec<f64> {
    let trimmed = arg.trim();
    let inner = if trimmed.starts_with('(') && trimmed.ends_with(')') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    inner
        .split(',')
        .filter_map(|s| s.trim().parse::<f64>().ok())
        .collect()
}

fn format_step_typed_value(arg: &str) -> String {
    let t = arg.trim();
    if t == "$" || t == "*" {
        return String::new();
    }
    if let Some(s) = parse_step_string(t) {
        return s;
    }
    if let (Some(open), Some(close)) = (t.find('('), t.rfind(')')) {
        if close > open {
            let inner = &t[open + 1..close];
            if let Some(s) = parse_step_string(inner) {
                return s;
            }
            return inner.trim().to_string();
        }
    }
    t.to_string()
}

pub(crate) fn split_top_level_args(args: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut start = 0usize;
    let bytes = args.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' {
            if in_string && i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                i += 2;
                continue;
            }
            in_string = !in_string;
        } else if !in_string {
            if b == b'(' {
                depth += 1;
            } else if b == b')' {
                depth = depth.saturating_sub(1);
            } else if b == b',' && depth == 0 {
                out.push(args[start..i].trim());
                start = i + 1;
            }
        }
        i += 1;
    }
    if start <= args.len() {
        let tail = args[start..].trim();
        if !tail.is_empty() || !out.is_empty() {
            out.push(tail);
        }
    }
    out
}

fn extract_string_list(arg: &str) -> Vec<String> {
    let trimmed = arg.trim();
    if trimmed == "$" || trimmed == "*" {
        return Vec::new();
    }
    let inner = if trimmed.starts_with('(') && trimmed.ends_with(')') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    split_top_level_args(inner)
        .into_iter()
        .filter_map(parse_step_string)
        .filter(|s| !s.is_empty())
        .collect()
}

pub(crate) fn parse_step_string(arg: &str) -> Option<String> {
    let trimmed = arg.trim();
    if trimmed == "$"
        || trimmed == "*"
        || !trimmed.starts_with('\'')
        || !trimmed.ends_with('\'')
        || trimmed.len() < 2
    {
        return None;
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    Some(decode_step_string(&inner.replace("''", "'")))
}

fn decode_step_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(pos) = rest.find("\\X2\\") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 4..];
        if let Some(end) = after.find("\\X0\\") {
            let hex = &after[..end];
            let mut units = Vec::new();
            let bytes = hex.as_bytes();
            let mut i = 0;
            while i + 3 < bytes.len() {
                if let Some(unit) = hex.get(i..i + 4)
                    && let Ok(u) = u16::from_str_radix(unit, 16)
                {
                    units.push(u);
                }
                i += 4;
            }
            if !units.is_empty() {
                out.push_str(&String::from_utf16_lossy(&units));
            }
            rest = &after[end + 4..];
        } else {
            out.push_str("\\X2\\");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_IFC: &str = r#"ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('ViewDefinition [CoordinationView_V2.0]'),'2;1');
FILE_NAME('bridge_model.ifc','2026-04-01T10:00:00',('Taro'),('MLIT'),'IfcOpenShell','BIM-Tool','');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#1=IFCPROJECT('0001',$,'\X2\5EFA7269\X0\A',$,$,$,$,$,$);
#2=IFCSITE('0002',$,'Tokyo Site',$,$,$,$,$,$,$,$,$,$,$);
#3=IFCBUILDING('0003',$,'Main Building',$,$,$,$,$,$,$,$,$);
#4=IFCBUILDINGSTOREY('0004',$,'1F',$,$,$,$,$,$,0.0);
#5=IFCBUILDINGSTOREY('0005',$,'2F',$,$,$,$,$,$,3.5);
#10=IFCCARTESIANPOINT((5.0,2.0,0.0));
#11=IFCDIRECTION((1.0,0.0,0.0));
#12=IFCAXIS2PLACEMENT3D(#10,$,#11);
#13=IFCLOCALPLACEMENT($,#12);
#14=IFCRECTANGLEPROFILEDEF(.AREA.,$,$,10.0,0.2);
#15=IFCEXTRUDEDAREASOLID(#14,$,$,3.0);
#16=IFCSHAPEREPRESENTATION($,'Body','SweptSolid',(#15));
#17=IFCPRODUCTDEFINITIONSHAPE($,$,(#16));
#6=IFCWALL('0006',$,'Wall-1',$,$,#13,#17,$);
#7=IFCWALL('0007',$,'Wall-2',$,$,$,$,$);
#20=IFCRELCONTAINEDINSPATIALSTRUCTURE('0020',$,$,$,(#6,#7),#4);
#21=IFCPROPERTYSINGLEVALUE('FireRating',$,IFCLABEL('2HR'),$);
#22=IFCPROPERTYSET('0022',$,'Pset_WallCommon',$,(#21));
ENDSEC;
END-ISO-10303-21;
"#;

    #[test]
    fn parses_ifc_header_hierarchy_and_renders_markdown_and_svg() {
        assert!(is_ifc(SAMPLE_IFC.as_bytes()));
        assert!(!is_ifc(b"ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('SCADEC'));\nENDSEC;"));

        let summary = inspect_ifc(SAMPLE_IFC.as_bytes()).expect("inspect_ifc");
        assert_eq!(summary.schema, "IFC4");
        assert_eq!(summary.file_name, "bridge_model.ifc");
        assert_eq!(summary.projects, vec!["建物A"]);
        assert_eq!(summary.sites, vec!["Tokyo Site"]);
        assert_eq!(summary.buildings, vec!["Main Building"]);
        assert_eq!(summary.storeys.len(), 2);
        assert_eq!(summary.storeys[1], ("2F".to_string(), Some(3.5)));
        assert_eq!(summary.storey_elements[0].0, "1F");
        assert_eq!(summary.storey_elements[0].1.get("IFCWALL"), Some(&2));
        assert_eq!(summary.property_sets[0].name, "Pset_WallCommon");
        assert_eq!(
            summary.property_sets[0].properties[0],
            ("FireRating".to_string(), "2HR".to_string())
        );

        let md = to_markdown(SAMPLE_IFC.as_bytes()).expect("to_markdown");
        assert!(md.contains("BIM/CIM IFC: 建物A"));
        assert!(md.contains("Pset_WallCommon"));
        assert!(md.contains("`IFCWALL`×2"));

        let svg = to_svg(SAMPLE_IFC.as_bytes()).expect("to_svg");
        assert!(svg.contains("<polygon"));
        assert!(svg.contains("Wall-1"));
        assert!(svg.contains("壁(Wall)"));
        assert!(svg.contains("階別平面図: 1F"));
        assert!(svg.contains("簡易 3D アイソメトリック投影"));
    }
}
