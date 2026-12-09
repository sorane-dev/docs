use wgpu::util::DeviceExt;

use crate::capture::{CopyTarget, Snapshot};
use crate::scene::{Vertex, View};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;

pub struct Viewport {
    config: wgpu::SurfaceConfiguration,
    color_format: wgpu::TextureFormat,
    depth: Option<wgpu::TextureView>,
    renderer: Renderer,
}

pub enum FrameStatus {
    Presented,
    Retry,
    Skipped,
}

struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    geometry: wgpu::Buffer,
    vertex_count: u32,
    view_buffer: wgpu::Buffer,
    view_bindings: wgpu::BindGroup,
}

impl Viewport {
    pub async fn new(
        instance: &wgpu::Instance,
        surface: &wgpu::Surface<'_>,
        vertices: &[Vertex],
    ) -> Result<(Self, wgpu::Backend), String> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(surface),
                ..Default::default()
            })
            .await
            .map_err(|error| error.to_string())?;
        let mut config = surface
            .get_default_config(&adapter, 1, 1)
            .ok_or("GPU cannot present to the viewport")?;
        // The browser may only expose a linear surface format. Use an sRGB
        // view so that the same shader produces the same display colors.
        let color_format = config.format.add_srgb_suffix();
        if color_format != config.format {
            config.view_formats.push(color_format);
        }
        let (device, queue) = request_device(&adapter).await?;
        let renderer = Renderer::new(device, queue, color_format, vertices);
        Ok((
            Self {
                config,
                color_format,
                depth: None,
                renderer,
            },
            adapter.get_info().backend,
        ))
    }

    pub fn draw(
        &mut self,
        surface: &wgpu::Surface<'_>,
        width: u32,
        height: u32,
        view: &View,
    ) -> Result<FrameStatus, &'static str> {
        if width == 0 || height == 0 {
            return Ok(FrameStatus::Skipped);
        }
        let max_size = self.renderer.device.limits().max_texture_dimension_2d;
        let width = width.min(max_size);
        let height = height.min(max_size);
        if self.depth.is_none() || self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            surface.configure(&self.renderer.device, &self.config);
            self.depth = Some(self.renderer.depth_texture(width, height));
        }
        use wgpu::CurrentSurfaceTexture::*;
        let (frame, reconfigure) = match surface.get_current_texture() {
            Success(frame) => (frame, false),
            Suboptimal(frame) => (frame, true),
            Outdated => {
                self.depth = None;
                return Ok(FrameStatus::Retry);
            }
            Timeout | Occluded => return Ok(FrameStatus::Skipped),
            Lost => return Err("GPU surface lost; reopen the viewer"),
            Validation => return Err("GPU surface validation failed"),
        };

        let color_view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.color_format),
            ..Default::default()
        });
        let mut encoder = self
            .renderer
            .device
            .create_command_encoder(&Default::default());
        self.renderer.paint(
            &mut encoder,
            &color_view,
            self.depth.as_ref().expect("viewport depth texture"),
            width as f32 / height as f32,
            view,
        );
        self.renderer.queue.submit([encoder.finish()]);
        frame.present();
        if reconfigure {
            self.depth = None;
        }
        Ok(FrameStatus::Presented)
    }

    pub fn snapshot(&self, width: u32, height: u32, view: &View) -> Result<Snapshot, String> {
        self.renderer
            .snapshot(self.color_format, width, height, view)
    }
}

/// Render into CPU-readable pixels for the native composition experiment.
#[cfg(not(target_arch = "wasm32"))]
pub struct Offscreen(Renderer);

#[cfg(not(target_arch = "wasm32"))]
impl Offscreen {
    pub async fn new(vertices: &[Vertex]) -> Result<Self, String> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .map_err(|error| error.to_string())?;
        let (device, queue) = request_device(&adapter).await?;
        Ok(Self(Renderer::new(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            vertices,
        )))
    }

    pub fn read_bgra(&self, width: u32, height: u32, view: &View) -> Result<Vec<u8>, String> {
        self.0
            .snapshot(wgpu::TextureFormat::Bgra8UnormSrgb, width, height, view)?
            .read_bgra()
    }
}

async fn request_device(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), String> {
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                .using_resolution(adapter.limits()),
            ..Default::default()
        })
        .await
        .map_err(|error| error.to_string())
}

impl Renderer {
    fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        vertices: &[Vertex],
    ) -> Self {
        let geometry = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("GLB vertices"),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let view_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("View"),
            contents: bytemuck::bytes_of(&View::default().uniform(1.0)),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("scene.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("3D viewport"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex_main"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Uint32],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment_main"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            primitive: Default::default(),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let view_bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("View"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view_buffer.as_entire_binding(),
            }],
        });

        Self {
            device,
            queue,
            pipeline,
            geometry,
            vertex_count: vertices.len() as u32,
            view_buffer,
            view_bindings,
        }
    }

    fn snapshot(
        &self,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        view: &View,
    ) -> Result<Snapshot, String> {
        let limit = self.device.limits().max_texture_dimension_2d.min(4096);
        if width == 0 || height == 0 || width > limit || height > limit {
            return Err(format!(
                "Offscreen target requires dimensions from 1 to {limit} pixels"
            ));
        }
        let mut target = CopyTarget::new(&self.device, format, width, height)?;
        self.paint(
            &mut target.encoder,
            &target.color_view,
            &self.depth_texture(width, height),
            width as f32 / height as f32,
            view,
        );
        Ok(target.submit(&self.device, &self.queue))
    }

    fn depth_texture(&self, width: u32, height: u32) -> wgpu::TextureView {
        self.device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Viewport depth"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default())
    }

    fn paint(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        aspect: f32,
        view: &View,
    ) {
        self.queue.write_buffer(
            &self.view_buffer,
            0,
            bytemuck::bytes_of(&view.uniform(aspect)),
        );
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.025,
                        g: 0.037,
                        b: 0.06,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.view_bindings, &[]);
        pass.set_vertex_buffer(0, self.geometry.slice(..));
        pass.draw(0..self.vertex_count, 0..1);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    const WIDTH: u32 = 256;
    const HEIGHT: u32 = 160;
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

    fn pixels(renderer: &Renderer, view: &View) -> Vec<u8> {
        let size = wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        };
        let color = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Test framebuffer"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let readback = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Test readback"),
            size: u64::from(WIDTH * HEIGHT * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = renderer.device.create_command_encoder(&Default::default());
        renderer.paint(
            &mut encoder,
            &color.create_view(&Default::default()),
            &renderer.depth_texture(WIDTH, HEIGHT),
            WIDTH as f32 / HEIGHT as f32,
            view,
        );
        encoder.copy_texture_to_buffer(
            color.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(WIDTH * 4),
                    ..Default::default()
                },
            },
            size,
        );
        renderer.queue.submit([encoder.finish()]);
        let (send, recv) = std::sync::mpsc::channel();
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            send.send(result).unwrap()
        });
        renderer
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        recv.recv().unwrap().unwrap();
        slice.get_mapped_range().to_vec()
    }

    fn covered_pixels(image: &[u8]) -> usize {
        image
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| *pixel != &image[..4])
            .count()
    }

    #[test]
    #[ignore = "requires an available wgpu adapter"]
    fn glb_depth_and_section_pixels() {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        eprintln!("{:?}", adapter.get_info());
        let (device, queue) = pollster::block_on(request_device(&adapter)).unwrap();
        let vertices = crate::scene::read_glb(crate::scene::FIXTURE)
            .unwrap()
            .vertices;
        let reversed: Vec<_> = vertices.rchunks_exact(3).flatten().copied().collect();
        let renderer = Renderer::new(device.clone(), queue.clone(), FORMAT, &vertices);
        let reversed_renderer = Renderer::new(device, queue, FORMAT, &reversed);
        let mut view = View::default();
        let original = pixels(&renderer, &view);
        let covered = covered_pixels(&original);
        assert!(covered > 3_000);
        assert!(
            original
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 120 && p[0] > p[2])
        );
        assert!(
            original
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[2] > 120 && p[2] > p[0])
        );

        for dx in [0.0, 250.0] {
            view.orbit(dx, 0.0);
            let normal = pixels(&renderer, &view);
            let reversed = pixels(&reversed_renderer, &view);
            let differences = normal
                .as_chunks::<4>()
                .0
                .iter()
                .zip(reversed.as_chunks::<4>().0)
                .filter(|(a, b)| a != b)
                .count();
            assert!(differences < 8, "draw order changed {differences} pixels");
        }
        assert!(
            pixels(&renderer, &view) != original,
            "orbit must change the image"
        );

        view = View::default();
        view.section = Some(0.0);
        let section = covered_pixels(&pixels(&renderer, &view));
        view.section = Some(0.3);
        let moved = covered_pixels(&pixels(&renderer, &view));
        assert!(0 < section && section < moved && moved < covered);
        eprintln!("fixture coverage: original {covered}, section {section}, moved {moved}");
    }
}
