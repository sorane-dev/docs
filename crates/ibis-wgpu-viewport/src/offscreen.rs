// SPDX-License-Identifier: AGPL-3.0-only

use super::{Renderer, Vertex};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

pub struct Offscreen {
    renderer: Renderer,
    target: Option<Target>,
}

struct Target {
    size: wgpu::Extent3d,
    color: wgpu::Texture,
    view: wgpu::TextureView,
    depth: wgpu::TextureView,
    buffer: wgpu::Buffer,
    stride: u32,
}

impl Offscreen {
    pub async fn new(vertices: &[Vertex]) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .map_err(|err| err.to_string())?;
        Ok(Self {
            renderer: Renderer::new(&adapter, FORMAT, vertices).await?,
            target: None,
        })
    }

    /// Draw opaque sRGB BGRA for the native compositor. Call on a worker.
    pub fn draw(&mut self, width: u32, height: u32, matrix: [f32; 16]) -> Result<Vec<u8>, String> {
        if width == 0 || height == 0 || width > 2048 || height > 2048 {
            return Err("Invalid viewport size".into());
        }
        let r = &self.renderer;
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        if self
            .target
            .as_ref()
            .is_none_or(|target| target.size != size)
        {
            let color = r.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Native viewport"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = color.create_view(&Default::default());
            let depth = r.depth_texture(width, height);
            let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
            let buffer = r.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Native viewport readback"),
                size: u64::from(stride) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            self.target = Some(Target {
                size,
                color,
                view,
                depth,
                buffer,
                stride,
            });
        }
        let target = self.target.as_ref().expect("offscreen target");
        let mut encoder = r.device.create_command_encoder(&Default::default());
        r.paint(&mut encoder, &target.view, &target.depth, matrix, 0);
        encoder.copy_texture_to_buffer(
            target.color.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &target.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(target.stride),
                    ..Default::default()
                },
            },
            size,
        );
        let submission = r.queue.submit([encoder.finish()]);
        let (send, recv) = std::sync::mpsc::channel();
        target
            .buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        let result = r.device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(5)),
        });
        if let Err(err) = result {
            target.buffer.unmap();
            return Err(err.to_string());
        }
        recv.recv_timeout(std::time::Duration::from_secs(1))
            .map_err(|err| err.to_string())?
            .map_err(|err| err.to_string())?;
        let mapped = target.buffer.slice(..).get_mapped_range();
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for row in mapped.chunks_exact(target.stride as usize) {
            pixels.extend_from_slice(&row[..(width * 4) as usize]);
        }
        drop(mapped);
        target.buffer.unmap();
        Ok(pixels)
    }
}
