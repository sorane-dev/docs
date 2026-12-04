// SPDX-License-Identifier: AGPL-3.0-only
//! Tessellate a bounded subset of IFC Body representations for native previews.

use super::*;
use glam::{DAffine3, DMat3, DVec2, DVec3};
use std::collections::{HashMap, HashSet};

type Entities = HashMap<u64, (String, String)>;
const MAX_TRIANGLES: usize = 20_000;
const MAX_BYTES: usize = 16 * 1024 * 1024;
/// Total representations and Body items examined across all products. Shared shapes are
/// re-tessellated per product, so without a file-wide budget a small shape referenced by
/// hundreds of thousands of products costs minutes of CPU even though few triangles are kept.
const MAX_BODY_ITEMS: usize = 8_192;

/// Deducts `n` work units, exhausting the budget when it cannot cover them.
fn spend(budget: &mut usize, n: usize) -> Option<()> {
    if n > *budget {
        *budget = 0;
        return None;
    }
    *budget -= n;
    Some(())
}

pub struct NativeIfcMesh {
    /// Centered scene in renderer coordinates (Y up), largest extent 2.
    pub triangles: Vec<[[f32; 3]; 3]>,
    pub parts: usize,
    pub omitted_parts: usize,
}

fn args<'a>(entities: &'a Entities, id: u64, kind: &str) -> Option<Vec<&'a str>> {
    let (actual, values) = entities.get(&id)?;
    (actual == kind).then(|| split_top_level_args(values))
}

fn vector(entities: &Entities, id: u64, kind: &str) -> Option<DVec3> {
    let args = args(entities, id, kind)?;
    let v = parse_f64_list(args.first()?);
    match v.as_slice() {
        [x, y] if x.is_finite() && y.is_finite() => Some(DVec3::new(*x, *y, 0.0)),
        [x, y, z] if x.is_finite() && y.is_finite() && z.is_finite() => {
            Some(DVec3::new(*x, *y, *z))
        }
        _ => None,
    }
}

fn axis(entities: &Entities, id: u64) -> Option<DAffine3> {
    let (kind, values) = entities.get(&id)?;
    let values = split_top_level_args(values);
    let origin = vector(entities, parse_ref(values.first()?)?, "IFCCARTESIANPOINT")?;
    let direction = |index, default| match values.get(index).map(|v: &&str| v.trim()) {
        None | Some("$" | "*") => Some(default),
        Some(value) => vector(entities, parse_ref(value)?, "IFCDIRECTION")?.try_normalize(),
    };
    let (z, x) = match kind.as_str() {
        "IFCAXIS2PLACEMENT3D" => (direction(1, DVec3::Z)?, direction(2, DVec3::X)?),
        "IFCAXIS2PLACEMENT2D" => (DVec3::Z, direction(1, DVec3::X)?),
        _ => return None,
    };
    let y = z.cross(x).try_normalize()?;
    Some(DAffine3::from_mat3_translation(
        DMat3::from_cols(y.cross(z), y, z),
        origin,
    ))
}

fn placement(entities: &Entities, id: u64, depth: usize) -> Option<DAffine3> {
    if depth >= 32 {
        return None;
    }
    let values = args(entities, id, "IFCLOCALPLACEMENT")?;
    let local = axis(entities, parse_ref(values.get(1)?)?)?;
    match values.first()?.trim() {
        "$" => Some(local),
        parent => Some(placement(entities, parse_ref(parent)?, depth + 1)? * local),
    }
}

fn profile(entities: &Entities, id: u64) -> Option<Vec<DVec3>> {
    let (kind, values) = entities.get(&id)?;
    let values = split_top_level_args(values);
    let mut points = match kind.as_str() {
        "IFCRECTANGLEPROFILEDEF" => {
            let transform = match values.get(2)?.trim() {
                "$" => DAffine3::IDENTITY,
                position => axis(entities, parse_ref(position)?)?,
            };
            let x = values.get(3)?.trim().parse::<f64>().ok()? * 0.5;
            let y = values.get(4)?.trim().parse::<f64>().ok()? * 0.5;
            if !(x > 0.0 && y > 0.0) {
                return None;
            }
            [(-x, -y), (x, -y), (x, y), (-x, y)]
                .map(|(x, y)| transform.transform_point3(DVec3::new(x, y, 0.0)))
                .to_vec()
        }
        "IFCARBITRARYCLOSEDPROFILEDEF" => {
            let curve = parse_ref(values.get(2)?)?;
            if let Some(points) = args(entities, curve, "IFCPOLYLINE") {
                parse_ref_list(points.first()?)
                    .into_iter()
                    .map(|id| vector(entities, id, "IFCCARTESIANPOINT"))
                    .collect::<Option<Vec<_>>>()?
            } else {
                let indexed = args(entities, curve, "IFCINDEXEDPOLYCURVE")?;
                // Explicit segments may include arcs or reorder the point list.
                if indexed.get(1)?.trim() != "$" {
                    return None;
                }
                let list = args(
                    entities,
                    parse_ref(indexed.first()?)?,
                    "IFCCARTESIANPOINTLIST2D",
                )?;
                let list = list.first()?.trim().strip_prefix('(')?.strip_suffix(')')?;
                split_top_level_args(list)
                    .into_iter()
                    .map(|point| match parse_f64_list(point).as_slice() {
                        [x, y] => Some(DVec3::new(*x, *y, 0.0)),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()?
            }
        }
        _ => return None,
    };
    if points.first() == points.last() {
        points.pop();
    }
    if !(3..=128).contains(&points.len()) || points.iter().any(|p| !p.is_finite() || p.z != 0.0) {
        return None;
    }
    let n = points.len();
    // A fan is valid only for a strictly convex, consistently wound polygon.
    let edge_side = |i: usize, j: usize| {
        let point = |k: usize| DVec2::new(points[k].x, points[k].y);
        let from = point(i);
        (point((i + 1) % n) - from).perp_dot(point(j) - from)
    };
    let sign = edge_side(0, 2).signum();
    if (0..n).any(|i| {
        (0..n)
            .filter(|j| *j != i && *j != (i + 1) % n)
            .any(|j| edge_side(i, j) * sign <= 0.0)
    }) {
        return None;
    }
    if sign < 0.0 {
        points.reverse();
    }
    Some(points)
}

fn extrude(
    entities: &Entities,
    item: u64,
    transform: DAffine3,
    triangles: &mut Vec<[DVec3; 3]>,
) -> Option<()> {
    let solid = args(entities, item, "IFCEXTRUDEDAREASOLID")?;
    let points = profile(entities, parse_ref(solid.first()?)?)?;
    let pose = match solid.get(1)?.trim() {
        "$" => transform,
        position => transform * axis(entities, parse_ref(position)?)?,
    };
    let direction = vector(entities, parse_ref(solid.get(2)?)?, "IFCDIRECTION")?.try_normalize()?;
    let depth = solid.get(3)?.trim().parse::<f64>().ok()?;
    if direction.z.abs() < 1e-9 || !depth.is_finite() || depth <= 0.0 {
        return None;
    }
    let n = points.len();
    if triangles.len() + 4 * n - 4 > MAX_TRIANGLES {
        return None;
    }
    let add = |face: [DVec3; 3]| {
        let mut face = face.map(|p| pose.transform_point3(p));
        if direction.z < 0.0 {
            face.swap(1, 2);
        }
        face
    };
    let delta = direction * depth;
    for i in 1..n - 1 {
        triangles.push(add([points[0], points[i + 1], points[i]]));
        triangles.push(add([
            points[0] + delta,
            points[i] + delta,
            points[i + 1] + delta,
        ]));
    }
    for i in 0..n {
        let (a, b) = (points[i], points[(i + 1) % n]);
        triangles.push(add([a, b, b + delta]));
        triangles.push(add([a, b + delta, a + delta]));
    }
    Some(())
}

pub fn read_native_ifc_mesh(data: &[u8]) -> Result<NativeIfcMesh, Error> {
    if data.len() > MAX_BYTES {
        return Err(Error::new(
            "IFC exceeds the native 3D preview limit (16 MiB)",
        ));
    }
    let parsed = parse_step(data)?;
    let entities = &parsed.entities;
    let cut: HashSet<_> = entities
        .values()
        .filter(|(kind, _)| kind == "IFCRELVOIDSELEMENT")
        .filter_map(|(_, values)| {
            split_top_level_args(values)
                .get(4)
                .and_then(|v| parse_ref(v))
        })
        .collect();
    let mut triangles = Vec::new();
    let mut parts = 0;
    let mut omitted_parts = 0;
    let mut budget = MAX_BODY_ITEMS;
    let mut products: Vec<_> = entities.iter().collect();
    products.sort_unstable_by_key(|(id, _)| **id);
    for (id, (kind, values)) in products {
        if !matches!(
            kind.as_str(),
            "IFCWALL"
                | "IFCWALLSTANDARDCASE"
                | "IFCSLAB"
                | "IFCCOLUMN"
                | "IFCBEAM"
                | "IFCDOOR"
                | "IFCWINDOW"
                | "IFCFOOTING"
                | "IFCROOF"
                | "IFCBUILDINGELEMENTPROXY"
        ) {
            continue;
        }
        if budget == 0 {
            omitted_parts += 1;
            continue;
        }
        let old = triangles.len();
        let mut read = || -> Option<Vec<u64>> {
            if cut.contains(id) {
                return None;
            }
            let product = split_top_level_args(values);
            let shape = args(
                entities,
                parse_ref(product.get(6)?)?,
                "IFCPRODUCTDEFINITIONSHAPE",
            )?;
            let mut bodies = Vec::new();
            for id in parse_ref_list(shape.get(2)?) {
                spend(&mut budget, 1)?;
                let items = (|| {
                    let rep = args(entities, id, "IFCSHAPEREPRESENTATION")?;
                    parse_step_string(rep.get(1)?)
                        .filter(|name| name.eq_ignore_ascii_case("Body"))?;
                    Some(parse_ref_list(rep.get(3)?))
                })()
                .unwrap_or_default();
                spend(&mut budget, items.len())?;
                bodies.extend(items);
            }
            (!bodies.is_empty()).then_some(bodies)
        };
        let transform = split_top_level_args(values)
            .get(5)
            .and_then(|p| match p.trim() {
                "$" => Some(DAffine3::IDENTITY),
                local => placement(entities, parse_ref(local)?, 0),
            });
        let added = read().zip(transform).is_some_and(|(items, pose)| {
            items
                .into_iter()
                .all(|item| extrude(entities, item, pose, &mut triangles).is_some())
        });
        if added
            && triangles[old..]
                .iter()
                .flatten()
                .all(|point| point.is_finite())
        {
            parts += 1;
        } else {
            omitted_parts += 1;
            triangles.truncate(old);
        }
    }
    let (mut min, mut max) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
    for p in triangles.iter().flatten() {
        min = min.min(*p);
        max = max.max(*p);
    }
    let extent = (max - min).max_element();
    if !extent.is_finite() || extent <= 0.0 || triangles.is_empty() {
        return Err(Error::new("No supported IFC extrusion geometry"));
    }
    let center = min + (max - min) * 0.5;
    let triangles = triangles
        .into_iter()
        .map(|face| {
            face.map(|p| {
                let p = ((p - center) * (2.0 / extent)).as_vec3();
                [p.x, p.z, -p.y]
            })
        })
        .collect();
    Ok(NativeIfcMesh {
        triangles,
        parts,
        omitted_parts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALL: &str = include_str!("../../../../test/fixtures/mesh-preview/preview-wall.ifc");

    #[test]
    fn native_ifc_reads_indexed_convex_extrusion() {
        let mesh = read_native_ifc_mesh(WALL.as_bytes()).unwrap();
        assert_eq!(
            (mesh.parts, mesh.omitted_parts, mesh.triangles.len()),
            (1, 0, 12)
        );
        let highest = mesh
            .triangles
            .iter()
            .flatten()
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((highest - 0.625).abs() < 1e-6);
    }

    #[test]
    fn native_ifc_omits_a_body_with_an_opening() {
        let source = WALL.replace(
            "#31=IFCPROPERTYSINGLEVALUE",
            "#100=IFCRELVOIDSELEMENT('opening',$,$,$,#12,#101);
#31=IFCPROPERTYSINGLEVALUE",
        );
        assert!(read_native_ifc_mesh(source.as_bytes()).is_err());
    }

    #[test]
    fn native_ifc_bounds_work_for_products_sharing_a_failing_body() {
        // Each extra product reuses one Body whose last item is missing, so every product would
        // tessellate the earlier items and then discard them. The file-wide budget stops this
        // (about 13 s in a debug build without the budget, well under 1 s with it).
        let items = vec!["#21"; 39].join(",");
        let walls: String = (1000..21_000)
            .map(|id| format!("#{id}=IFCWALL('g',$,$,$,$,#28,#51,$,$);\n"))
            .collect();
        let source = WALL.replace(
            "ENDSEC;\nEND-ISO",
            &format!(
                "#50=IFCSHAPEREPRESENTATION(#11,'Body','SweptSolid',({items},#999));\n\
                 #51=IFCPRODUCTDEFINITIONSHAPE($,$,(#50));\n{walls}ENDSEC;\nEND-ISO"
            ),
        );
        let started = std::time::Instant::now();
        let mesh = read_native_ifc_mesh(source.as_bytes()).unwrap();
        assert_eq!((mesh.parts, mesh.omitted_parts), (1, 20_000));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn native_ifc_keeps_parts_within_the_budget() {
        let walls: String = (1000..1100)
            .map(|id| format!("#{id}=IFCWALL('g',$,$,$,$,#28,#23,$,$);\n"))
            .collect();
        let source = WALL.replace("ENDSEC;\nEND-ISO", &format!("{walls}ENDSEC;\nEND-ISO"));
        let mesh = read_native_ifc_mesh(source.as_bytes()).unwrap();
        assert_eq!((mesh.parts, mesh.omitted_parts), (101, 0));
    }
}
