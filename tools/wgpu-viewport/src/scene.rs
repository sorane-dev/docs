use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

const MODEL: &[u8] = include_bytes!("../fixtures/intersecting-boxes.glb");

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    color: [f32; 3],
}

pub fn fixture_vertices() -> Vec<Vertex> {
    let glb = gltf::Gltf::from_slice(MODEL).expect("valid bundled GLB");
    let scene = glb.default_scene().expect("fixture has a default scene");
    let blob = glb.blob.as_deref().expect("fixture has embedded buffers");
    let mut vertices = Vec::new();
    for node in scene.nodes() {
        append_node(node, Mat4::IDENTITY, blob, &mut vertices);
    }
    vertices
}

fn append_node(node: gltf::Node<'_>, parent: Mat4, blob: &[u8], vertices: &mut Vec<Vertex>) {
    let transform = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
    let normal_transform = transform.inverse().transpose();
    if let Some(mesh) = node.mesh() {
        for primitive in mesh.primitives() {
            assert_eq!(primitive.mode(), gltf::mesh::Mode::Triangles);
            let reader = primitive.reader(|buffer| {
                matches!(buffer.source(), gltf::buffer::Source::Bin).then_some(blob)
            });
            let positions: Vec<_> = reader
                .read_positions()
                .expect("fixture positions")
                .collect();
            let normals: Vec<_> = reader.read_normals().expect("fixture normals").collect();
            let [r, g, b, _] = primitive
                .material()
                .pbr_metallic_roughness()
                .base_color_factor();
            for index in reader.read_indices().expect("fixture indices").into_u32() {
                let index = index as usize;
                vertices.push(Vertex {
                    position: transform
                        .transform_point3(Vec3::from(positions[index]))
                        .to_array(),
                    normal: normal_transform
                        .transform_vector3(Vec3::from(normals[index]))
                        .normalize()
                        .to_array(),
                    color: [r, g, b],
                });
            }
        }
    }
    for child in node.children() {
        append_node(child, transform, blob, vertices);
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct ViewUniform {
    view_proj: [[f32; 4]; 4],
    section: [f32; 4],
}

pub struct View {
    yaw: f32,
    pitch: f32,
    distance: f32,
    pub section: Option<f32>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            yaw: 0.55,
            pitch: 0.32,
            distance: 4.3,
            section: None,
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

    pub fn uniform(&self, aspect: f32) -> ViewUniform {
        let eye = self.distance
            * Vec3::new(
                self.yaw.sin() * self.pitch.cos(),
                self.pitch.sin(),
                self.yaw.cos() * self.pitch.cos(),
            );
        let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let projection = Mat4::perspective_rh(42.0_f32.to_radians(), aspect, 0.05, 50.0);
        ViewUniform {
            view_proj: (projection * view).to_cols_array_2d(),
            section: [
                self.section.unwrap_or_default(),
                f32::from(self.section.is_some()),
                0.0,
                0.0,
            ],
        }
    }
}
