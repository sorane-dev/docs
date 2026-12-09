// SPDX-License-Identifier: AGPL-3.0-only

use glam::{Mat4, Vec3};
use ibis_wgpu_viewport::{Offscreen, Vertex};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Camera {
    yaw: f32,
    pitch: f32,
    pub(crate) distance: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.63,
            pitch: 0.32,
            distance: 5.1,
        }
    }
}

impl Camera {
    pub(crate) fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw - dx * 0.008).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + dy * 0.008).clamp(-1.45, 1.45);
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn matrix(self, aspect: f32) -> [f32; 16] {
        let eye = Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.cos() * self.pitch.cos(),
        ) * self.distance;
        let fov = 2.0 * ((42_f32.to_radians() * 0.5).tan() / aspect.min(1.0)).atan();
        (Mat4::perspective_rh(fov, aspect, 0.01, 100.0)
            * Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y))
        .to_cols_array()
    }
}

pub(crate) fn open_scene(bytes: &[u8]) -> Result<(Offscreen, usize, usize), String> {
    let scene = ibis_formats::ifc::read_native_ifc_mesh(bytes).map_err(|err| err.to_string())?;
    let vertices: Vec<_> = scene
        .triangles
        .iter()
        .flat_map(|triangle| {
            let [a, b, c] = triangle.map(Vec3::from_array);
            let normal = (b - a).cross(c - a).normalize_or_zero().to_array();
            triangle.map(|position| Vertex {
                position,
                normal,
                color: [0.45, 0.65, 0.85],
                express_id: 0,
            })
        })
        .collect();
    let renderer = pollster::block_on(Offscreen::new(&vertices))?;
    Ok((renderer, scene.parts, scene.omitted_parts))
}

#[cfg(test)]
mod tests {
    use super::{Camera, open_scene};

    #[test]
    #[ignore = "requires a native Metal or Vulkan adapter"]
    fn ifc_orbit_and_reset_render_expected_frames() {
        let bytes = include_bytes!("../../../test/fixtures/mesh-preview/preview-wall.ifc");
        let (mut renderer, parts, omitted) = open_scene(bytes).expect("open the wall fixture");
        assert_eq!((parts, omitted), (1, 0));

        // An unaligned row width exercises removal of the GPU readback padding.
        let (width, height) = (257, 193);
        let aspect = width as f32 / height as f32;
        let mut camera = Camera::default();
        let initial = renderer
            .draw(width, height, camera.matrix(aspect))
            .expect("draw the initial view");
        assert_eq!(initial.len(), (width * height * 4) as usize);
        let background = &initial[..4];
        let initial_pixels = initial.chunks_exact(4);
        assert!(initial_pixels.clone().all(|pixel| pixel[3] == 255));
        let foreground = initial_pixels.filter(|pixel| *pixel != background).count();
        assert!(foreground > 100, "the wall must occupy visible pixels");

        camera.orbit(92.0, 28.0);
        let orbited = renderer
            .draw(width, height, camera.matrix(aspect))
            .expect("draw the rotated view");
        assert_eq!(orbited.len(), initial.len());
        let orbited_pixels = orbited.chunks_exact(4);
        assert!(
            orbited_pixels
                .clone()
                .filter(|pixel| *pixel != background)
                .count()
                > 100
        );
        let changed = initial
            .chunks_exact(4)
            .zip(orbited_pixels)
            .filter(|(before, after)| before != after)
            .count();
        assert!(changed > 100, "rotation must move the visible wall");

        camera.reset();
        let reset = renderer
            .draw(width, height, camera.matrix(aspect))
            .expect("redraw after resetting the view");
        assert!(reset == initial, "reset must restore every pixel");
        eprintln!("IFC wall: {foreground} foreground pixels, {changed} changed after orbit");
    }
}
