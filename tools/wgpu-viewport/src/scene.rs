use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use serde::Deserialize;

pub const FIXTURE: &[u8] = include_bytes!("../fixtures/intersecting-boxes.glb");
pub const MAX_GLB_BYTES: usize = 64 * 1024 * 1024;
const MAX_VERTICES: usize = 3_000_000;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    color: [f32; 3],
    express_id: u32,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IfcPart {
    pub express_id: u32,
    pub global_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub object_type: String,
}

#[derive(Default)]
pub struct Scene {
    pub vertices: Vec<Vertex>,
    pub parts: HashMap<u32, IfcPart>,
}

impl Scene {
    pub fn pick(&self, view: &View, x: f32, y: f32, aspect: f32) -> Option<u32> {
        if self.parts.is_empty() {
            return None;
        }
        let inverse = view.view_projection(aspect).inverse();
        let origin = inverse.project_point3(Vec3::new(x, y, 0.0));
        let ray = inverse.project_point3(Vec3::new(x, y, 1.0)) - origin;
        let mut nearest = 1.0;
        let mut selected = 0;
        for triangle in self.vertices.as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(|vertex| Vec3::from(vertex.position));
            if let Some(distance) = intersection(origin, ray, a, b, c)
                && distance < nearest
                && view
                    .section
                    .is_none_or(|plane| (origin + ray * distance).x <= plane)
            {
                nearest = distance;
                selected = triangle[0].express_id;
            }
        }
        self.parts.contains_key(&selected).then_some(selected)
    }
}

fn intersection(origin: Vec3, ray: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let ab = b - a;
    let ac = c - a;
    let p = ray.cross(ac);
    let determinant = ab.dot(p);
    if determinant.abs() <= f32::EPSILON {
        return None;
    }
    let displacement = origin - a;
    let inverse = determinant.recip();
    let u = displacement.dot(p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = displacement.cross(ab);
    let v = ray.dot(q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = ac.dot(q) * inverse;
    (distance >= 0.0).then_some(distance)
}

pub fn read_glb(bytes: &[u8]) -> Result<Scene, String> {
    if bytes.len() > MAX_GLB_BYTES {
        return Err("GLB exceeds the 64 MiB input limit".into());
    }
    if !bytes.starts_with(b"glTF") {
        return Err("Expected a binary glTF (GLB) file".into());
    }
    let glb = gltf::Gltf::from_slice(bytes).map_err(|error| error.to_string())?;
    let scene = glb
        .default_scene()
        .or_else(|| glb.scenes().next())
        .ok_or("GLB has no scene")?;
    let blob = glb
        .blob
        .as_deref()
        .ok_or("GLB has no embedded binary buffer")?;
    for buffer in glb.buffers() {
        if !matches!(buffer.source(), gltf::buffer::Source::Bin) || buffer.length() > blob.len() {
            return Err("GLB must have complete embedded buffers".into());
        }
    }

    let mut output = Scene::default();
    for node in scene.nodes() {
        append_node(node, Mat4::IDENTITY, blob, 0, &mut output)?;
    }
    let vertices = &mut output.vertices;
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for vertex in vertices.iter() {
        let position = Vec3::from(vertex.position);
        min = min.min(position);
        max = max.max(position);
    }
    let span = max - min;
    let extent = span.max_element();
    if vertices.is_empty() || !extent.is_finite() || extent <= 0.0 {
        return Err("GLB scene has no usable extent".into());
    }
    let center = min + span * 0.5;
    for vertex in vertices {
        vertex.position = ((Vec3::from(vertex.position) - center) / extent * 2.0).to_array();
    }
    Ok(output)
}

fn append_node(
    node: gltf::Node<'_>,
    parent: Mat4,
    blob: &[u8],
    depth: usize,
    scene: &mut Scene,
) -> Result<(), &'static str> {
    if depth > 64 {
        return Err("GLB scene hierarchy is too deep");
    }
    let transform = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    let normal_transform = transform.inverse().transpose();
    if let Some(mesh) = node.mesh() {
        let express_id = read_part(&node, &mut scene.parts)?;
        for primitive in mesh.primitives() {
            append_primitive(
                primitive,
                transform,
                normal_transform,
                blob,
                express_id,
                &mut scene.vertices,
            )?;
        }
    }
    for child in node.children() {
        append_node(child, transform, blob, depth + 1, scene)?;
    }
    Ok(())
}

fn read_part(
    node: &gltf::Node<'_>,
    parts: &mut HashMap<u32, IfcPart>,
) -> Result<u32, &'static str> {
    let Some(extras) = node.extras() else {
        return Ok(0);
    };
    // glTF extras may be any JSON value. Only objects with our own property are relevant.
    let mut metadata: serde_json::Value =
        serde_json::from_str(extras.get()).map_err(|_| "Invalid glTF node extras")?;
    let Some(metadata) = metadata
        .as_object_mut()
        .and_then(|object| object.remove("ibisIfc"))
    else {
        return Ok(0);
    };
    let part: IfcPart =
        serde_json::from_value(metadata).map_err(|_| "Invalid ibisIfc node extras")?;
    let id = part.express_id;
    if id == 0 || part.global_id.is_empty() {
        return Err("IFC part needs a positive Express ID and a GlobalId");
    }
    use std::collections::hash_map::Entry;
    match parts.entry(id) {
        Entry::Vacant(entry) => {
            entry.insert(part);
        }
        Entry::Occupied(entry) if entry.get() != &part => {
            return Err("Conflicting metadata for the same IFC Express ID");
        }
        Entry::Occupied(_) => {}
    }
    Ok(id)
}

fn append_primitive(
    primitive: gltf::Primitive<'_>,
    transform: Mat4,
    normal_transform: Mat4,
    blob: &[u8],
    express_id: u32,
    vertices: &mut Vec<Vertex>,
) -> Result<(), &'static str> {
    if primitive.mode() != gltf::mesh::Mode::Triangles {
        return Err("GLB must contain triangle primitives");
    }
    let reader = primitive.reader(|_| Some(blob));
    let raw_positions = reader
        .read_positions()
        .ok_or("GLB has invalid or missing positions")?;
    let position_count = raw_positions.len();
    let count = primitive
        .indices()
        .map_or(position_count, |accessor| accessor.count());
    if position_count > MAX_VERTICES || count > MAX_VERTICES - vertices.len() {
        return Err("GLB exceeds the vertex limit");
    }
    if !count.is_multiple_of(3) {
        return Err("GLB has incomplete triangles");
    }
    let positions: Vec<_> = raw_positions
        .map(|position| transform.transform_point3(position.into()))
        .collect();
    let normals = reader.read_normals();
    let colors = reader.read_colors(0);
    if let Some(values) = &normals
        && values.len() != position_count
    {
        return Err("GLB normal count differs from its position count");
    }
    if let Some(values) = &colors
        && values.clone().into_rgb_f32().len() != position_count
    {
        return Err("GLB color count differs from its position count");
    }
    let normals = normals.map(|values| values.collect::<Vec<_>>());
    let colors = colors.map(|values| values.into_rgb_f32().collect::<Vec<_>>());
    let indices = match reader.read_indices() {
        Some(values) => values.into_u32().collect::<Vec<_>>(),
        None if primitive.indices().is_none() => (0..positions.len() as u32).collect(),
        None => return Err("GLB has invalid index data"),
    };
    if indices.len() != count {
        return Err("GLB has incomplete index data");
    }
    let [r, g, b, _] = primitive
        .material()
        .pbr_metallic_roughness()
        .base_color_factor();
    let base_color = Vec3::new(r, g, b);
    for triangle in indices.as_chunks::<3>().0 {
        let indices = triangle.map(|index| index as usize);
        let [Some(&a), Some(&b), Some(&c)] = indices.map(|index| positions.get(index)) else {
            return Err("GLB index is outside its position buffer");
        };
        if !a.is_finite() || !b.is_finite() || !c.is_finite() {
            return Err("GLB contains a non-finite position");
        }
        let face_normal = (b - a).cross(c - a).normalize_or_zero();
        for (index, position) in indices.into_iter().zip([a, b, c]) {
            let normal = normals
                .as_ref()
                .and_then(|values| values.get(index))
                .map(|value| {
                    normal_transform
                        .transform_vector3((*value).into())
                        .normalize_or_zero()
                })
                .filter(|value| value.length_squared() > 0.0)
                .unwrap_or(face_normal);
            let color = colors
                .as_ref()
                .and_then(|values| values.get(index))
                .map_or(base_color, |value| base_color * Vec3::from(*value));
            vertices.push(Vertex {
                position: position.to_array(),
                normal: normal.to_array(),
                color: color.to_array(),
                express_id,
            });
        }
    }
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct ViewUniform {
    view_proj: [[f32; 4]; 4],
    section: [f32; 4],
    selection: [u32; 4],
}

pub struct View {
    yaw: f32,
    pitch: f32,
    distance: f32,
    pub section: Option<f32>,
    pub selected: Option<u32>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            yaw: 0.55,
            pitch: 0.32,
            distance: 4.3,
            section: None,
            selected: None,
        }
    }
}

impl View {
    pub fn orbit(&mut self, dx: f64, dy: f64) {
        self.yaw = (self.yaw - dx as f32 * 0.008).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + dy as f32 * 0.008).clamp(-1.45, 1.45);
    }

    pub fn zoom(&mut self, steps: f32) {
        self.distance = (self.distance * (-0.1 * steps).exp()).clamp(1.6, 12.0);
    }

    fn view_projection(&self, aspect: f32) -> Mat4 {
        let eye = self.distance
            * Vec3::new(
                self.yaw.sin() * self.pitch.cos(),
                self.pitch.sin(),
                self.yaw.cos() * self.pitch.cos(),
            );
        let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let projection = Mat4::perspective_rh(42.0_f32.to_radians(), aspect, 0.05, 50.0);
        projection * view
    }

    pub fn uniform(&self, aspect: f32) -> ViewUniform {
        ViewUniform {
            view_proj: self.view_projection(aspect).to_cols_array_2d(),
            section: [
                self.section.unwrap_or_default(),
                f32::from(self.section.is_some()),
                0.0,
                0.0,
            ],
            selection: [self.selected.unwrap_or(0), 0, 0, 0],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_uses_the_nearest_visible_surface_with_or_without_metadata() {
        let mut scene = Scene::default();
        for (id, x) in [(0, 0.8), (16_777_217, 0.5), (5, -0.5)] {
            for (y, z) in [(-1.0, -1.0), (1.0, -1.0), (0.0, 1.0)] {
                scene.vertices.push(Vertex {
                    position: [x, y, z],
                    express_id: id,
                    ..Vertex::zeroed()
                });
            }
            if id != 0 {
                let part = serde_json::from_value(serde_json::json!({
                    "expressId": id, "globalId": id.to_string(), "type": "IFCWALL"
                }))
                .unwrap();
                scene.parts.insert(id, part);
            }
        }
        let mut view = View {
            yaw: std::f32::consts::FRAC_PI_2,
            pitch: 0.0,
            ..Default::default()
        };
        assert_eq!(scene.pick(&view, 0.0, 0.0, 1.0), None);
        view.section = Some(0.6);
        assert_eq!(scene.pick(&view, 0.0, 0.0, 1.0), Some(16_777_217));
        view.section = Some(0.0);
        assert_eq!(scene.pick(&view, 0.0, 0.0, 1.0), Some(5));
        view.section = Some(-0.6);
        assert_eq!(scene.pick(&view, 0.0, 0.0, 1.0), None);
    }
}
