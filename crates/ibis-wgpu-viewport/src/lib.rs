// SPDX-License-Identifier: AGPL-3.0-only

use bytemuck::{Pod, Zeroable};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;
use wgpu::util::DeviceExt;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;
#[cfg(target_arch = "wasm32")]
const MAX_TRIANGLES: usize = 300_000;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 3],
    pub express_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct View {
    view_proj: [f32; 16],
    section: [f32; 4],
    selection: [u32; 4],
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub struct MeshViewport {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    color_format: wgpu::TextureFormat,
    depth: Option<wgpu::TextureView>,
    renderer: Renderer,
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

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
impl MeshViewport {
    pub async fn create(
        canvas: web_sys::HtmlCanvasElement,
        positions: Vec<f32>,
        normals: Vec<f32>,
        colors: Vec<f32>,
        element_ids: Vec<u32>,
    ) -> Result<MeshViewport, String> {
        let count = element_ids.len();
        if count == 0
            || count > MAX_TRIANGLES
            || positions.len() != count * 9
            || normals.len() != positions.len()
            || colors.len() != positions.len()
        {
            return Err("Invalid mesh arrays".into());
        }
        let vertices: Vec<_> = positions
            .as_chunks::<3>()
            .0
            .iter()
            .zip(normals.as_chunks::<3>().0)
            .zip(colors.as_chunks::<3>().0)
            .enumerate()
            .map(|(i, ((position, normal), color))| Vertex {
                position: *position,
                normal: *normal,
                color: *color,
                express_id: element_ids[i / 3],
            })
            .collect();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|err| err.to_string())?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(|err| err.to_string())?;
        let mut config = surface
            .get_default_config(&adapter, 1, 1)
            .ok_or("GPU cannot present to the viewport")?;
        let color_format = config.format.add_srgb_suffix();
        if color_format != config.format {
            config.view_formats.push(color_format);
        }
        let renderer = Renderer::new(&adapter, color_format, &vertices).await?;
        Ok(Self {
            surface,
            config,
            color_format,
            depth: None,
            renderer,
        })
    }

    pub fn draw(
        &mut self,
        width: u32,
        height: u32,
        matrix: &[f32],
        selected: u32,
    ) -> Result<(), String> {
        let view_proj: [f32; 16] = matrix.try_into().map_err(|_| "Invalid view matrix")?;
        if width == 0 || height == 0 {
            return Ok(());
        }
        let limit = self.renderer.device.limits().max_texture_dimension_2d;
        let (width, height) = (width.min(limit), height.min(limit));
        if self.depth.is_none() || self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.renderer.device, &self.config);
            self.depth = Some(self.renderer.depth_texture(width, height));
        }
        use wgpu::CurrentSurfaceTexture::*;
        let (frame, reconfigure) = match self.surface.get_current_texture() {
            Success(frame) => (frame, false),
            Suboptimal(frame) => (frame, true),
            Outdated => {
                self.depth = None;
                return Ok(());
            }
            Timeout | Occluded => return Ok(()),
            Lost | Validation => return Err("WebGPU surface is unavailable".into()),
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
            self.depth.as_ref().expect("viewport depth"),
            view_proj,
            selected,
        );
        self.renderer.queue.submit([encoder.finish()]);
        frame.present();
        if reconfigure {
            self.depth = None;
        }
        Ok(())
    }
}

impl Renderer {
    async fn new(
        adapter: &wgpu::Adapter,
        color_format: wgpu::TextureFormat,
        vertices: &[Vertex],
    ) -> Result<Self, String> {
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                ..Default::default()
            })
            .await
            .map_err(|err| err.to_string())?;
        let geometry = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Mesh vertices"),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let view_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("View"),
            size: size_of::<View>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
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
                targets: &[Some(color_format.into())],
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
        Ok(Self {
            device,
            queue,
            pipeline,
            geometry,
            vertex_count: vertices.len() as u32,
            view_buffer,
            view_bindings,
        })
    }

    fn paint(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        view_proj: [f32; 16],
        selected: u32,
    ) {
        self.queue.write_buffer(
            &self.view_buffer,
            0,
            bytemuck::bytes_of(&View {
                view_proj,
                section: [0.0; 4],
                selection: [selected, 0, 0, 0],
            }),
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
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
}

#[cfg(not(target_arch = "wasm32"))]
mod offscreen;
#[cfg(not(target_arch = "wasm32"))]
pub use offscreen::Offscreen;
