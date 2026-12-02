use futures_channel::oneshot;

pub struct CopyTarget {
    texture: wgpu::Texture,
    buffer: wgpu::Buffer,
    size: wgpu::Extent3d,
    pitch: u32,
    bgra: bool,
    pub color_view: wgpu::TextureView,
    pub encoder: wgpu::CommandEncoder,
}

pub struct Snapshot {
    #[cfg(not(target_arch = "wasm32"))]
    device: wgpu::Device,
    #[cfg(not(target_arch = "wasm32"))]
    submission: wgpu::SubmissionIndex,
    buffer: wgpu::Buffer,
    mapped: oneshot::Receiver<Result<(), wgpu::BufferAsyncError>>,
    size: wgpu::Extent3d,
    pitch: u32,
    bgra: bool,
}

impl CopyTarget {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let bgra = match format {
            wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Rgba8Unorm => false,
            wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Bgra8Unorm => true,
            _ => {
                return Err(format!(
                    "PNG export does not support color format {format:?}"
                ));
            }
        };
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("PNG color target"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let pitch = (width * 4).div_ceil(alignment) * alignment;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("PNG readback"),
            size: u64::from(pitch) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let color_view = texture.create_view(&Default::default());
        let encoder = device.create_command_encoder(&Default::default());
        Ok(Self {
            texture,
            buffer,
            size,
            pitch,
            bgra,
            color_view,
            encoder,
        })
    }

    pub fn submit(mut self, _device: &wgpu::Device, queue: &wgpu::Queue) -> Snapshot {
        self.encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(self.pitch),
                    ..Default::default()
                },
            },
            self.size,
        );
        let _submission = queue.submit([self.encoder.finish()]);
        let (sender, mapped) = oneshot::channel();
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        Snapshot {
            #[cfg(not(target_arch = "wasm32"))]
            device: _device.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            submission: _submission,
            buffer: self.buffer,
            mapped,
            size: self.size,
            pitch: self.pitch,
            bgra: self.bgra,
        }
    }
}

impl Snapshot {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn wait(&self) -> Result<(), String> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(self.submission.clone()),
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    async fn pixels(self, bgra: bool) -> Result<Vec<u8>, String> {
        self.mapped
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        let view = self.buffer.slice(..).get_mapped_range();
        let row_size = self.size.width as usize * 4;
        let mut pixels = Vec::with_capacity(row_size * self.size.height as usize);
        for row in view.chunks_exact(self.pitch as usize) {
            pixels.extend_from_slice(&row[..row_size]);
        }
        drop(view);
        self.buffer.unmap();
        if self.bgra != bgra {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }

        Ok(pixels)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_bgra(self) -> Result<Vec<u8>, String> {
        self.wait()?;
        pollster::block_on(self.pixels(true))
    }

    pub async fn encode(
        self,
        section: Option<f32>,
        part: Option<(u32, String)>,
    ) -> Result<Vec<u8>, String> {
        let (width, height) = (self.size.width, self.size.height);
        let rgba = self.pixels(false).await?;
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        if let Some(x) = section {
            encoder
                .add_itxt_chunk("SectionX".into(), x.to_string())
                .map_err(|error| error.to_string())?;
        }
        if let Some((id, global_id)) = part {
            encoder
                .add_itxt_chunk("IfcExpressId".into(), id.to_string())
                .map_err(|error| error.to_string())?;
            encoder
                .add_itxt_chunk("IfcGlobalId".into(), global_id)
                .map_err(|error| error.to_string())?;
        }
        let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
        writer
            .write_image_data(&rgba)
            .map_err(|error| error.to_string())?;
        writer.finish().map_err(|error| error.to_string())?;
        Ok(png)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an available wgpu adapter"]
    fn png_capture_keeps_srgb_color_and_metadata_with_a_padded_stride() {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let mut target =
            CopyTarget::new(&device, wgpu::TextureFormat::Bgra8UnormSrgb, 17, 2).unwrap();
        drop(
            target
                .encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target.color_view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 1.0,
                                g: 0.0,
                                b: 0.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                }),
        );
        let snapshot = target.submit(&device, &queue);
        snapshot.wait().unwrap();
        let png =
            pollster::block_on(snapshot.encode(Some(-0.125), Some((7, "test-id".into())))).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((frame.width, frame.height), (17, 2));
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [255, 0, 0, 255])
        );
        let text: std::collections::HashMap<_, _> = reader
            .info()
            .utf8_text
            .iter()
            .map(|chunk| (chunk.keyword.as_str(), chunk.get_text().unwrap()))
            .collect();
        assert_eq!(text["SectionX"], "-0.125");
        assert_eq!(text["IfcExpressId"], "7");
        assert_eq!(text["IfcGlobalId"], "test-id");
    }
}
