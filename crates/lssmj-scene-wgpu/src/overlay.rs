//! Textured RGBA8 overlay images (preview images, thumbnails, icons) drawn by
//! [`SceneWgpuBackend`](crate::SceneWgpuBackend) after glass panels and before
//! the HUD/glyph layers.

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

/// One RGBA8 image overlay quad in physical pixels (top-left origin).
#[derive(Clone, Debug, PartialEq)]
pub struct UiImage {
    /// Destination rectangle `[x, y, width, height]` in pixels.
    pub rect_px: [f32; 4],
    /// Corner radius in pixels (`0` = square corners).
    pub corner_radius_px: f32,
    /// Source image width in pixels.
    pub width: u32,
    /// Source image height in pixels.
    pub height: u32,
    /// Row-major RGBA8 pixels (`width * height * 4` bytes, sRGB).
    pub rgba8: Vec<u8>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct UiImageVertex {
    clip: [f32; 2],
    uv: [f32; 2],
    rect: [f32; 4],
    meta: [f32; 2],
}

pub(crate) struct UiImageRenderer {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

pub(crate) struct GpuUiImage {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
}

impl UiImageRenderer {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("ui_image.wgsl"));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lssmj-ui-image-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lssmj-ui-image-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<UiImageVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 8,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 16,
                    shader_location: 2,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 32,
                    shader_location: 3,
                },
            ],
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lssmj-ui-image-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_ui_image"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(vertex_layout)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_ui_image"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("lssmj-ui-image-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            layout,
            pipeline,
            sampler,
        }
    }

    /// Validates and uploads overlay images for the current viewport size.
    /// Invalid images (non-finite/empty rect, wrong pixel length, dimensions
    /// beyond the device limit) are skipped.
    pub(crate) fn build_layers(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport_width: u32,
        viewport_height: u32,
        images: &[UiImage],
    ) -> Vec<GpuUiImage> {
        let max_dim = device.limits().max_texture_dimension_2d;
        let vw = viewport_width.max(1) as f32;
        let vh = viewport_height.max(1) as f32;
        let mut layers = Vec::new();
        for image in images {
            let [x, y, w, h] = image.rect_px;
            if !x.is_finite()
                || !y.is_finite()
                || !w.is_finite()
                || !h.is_finite()
                || w <= 0.0
                || h <= 0.0
            {
                continue;
            }
            if image.width == 0
                || image.height == 0
                || image.width > max_dim
                || image.height > max_dim
            {
                continue;
            }
            if (image.width as usize)
                .checked_mul(image.height as usize)
                .and_then(|pixels| pixels.checked_mul(4))
                != Some(image.rgba8.len())
            {
                continue;
            }
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("lssmj-ui-image-texture"),
                size: wgpu::Extent3d {
                    width: image.width,
                    height: image.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &image.rgba8,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(image.width * 4),
                    rows_per_image: Some(image.height),
                },
                wgpu::Extent3d {
                    width: image.width,
                    height: image.height,
                    depth_or_array_layers: 1,
                },
            );
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("lssmj-ui-image-bind-group"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            let x0 = x;
            let y0 = y;
            let x1 = x + w;
            let y1 = y + h;
            let clip = |px: f32, py: f32| [px / vw * 2.0 - 1.0, 1.0 - py / vh * 2.0];
            let rect = [x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5];
            let meta = [image.corner_radius_px.max(0.0), 0.0];
            let corners = [
                (x0, y0, 0.0, 0.0),
                (x1, y0, 1.0, 0.0),
                (x1, y1, 1.0, 1.0),
                (x0, y0, 0.0, 0.0),
                (x1, y1, 1.0, 1.0),
                (x0, y1, 0.0, 1.0),
            ];
            let mut vertices = [UiImageVertex::zeroed(); 6];
            for (index, (px, py, u, v)) in corners.into_iter().enumerate() {
                vertices[index] = UiImageVertex {
                    clip: clip(px, py),
                    uv: [u, v],
                    rect,
                    meta,
                };
            }
            let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("lssmj-ui-image-vertices"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            layers.push(GpuUiImage {
                _texture: texture,
                bind_group,
                vertex_buffer,
            });
        }
        layers
    }

    pub(crate) fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        layers: &[GpuUiImage],
        surface_view: &wgpu::TextureView,
    ) {
        if layers.is_empty() {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("lssmj-ui-image-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: surface_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        for layer in layers {
            pass.set_bind_group(0, &layer.bind_group, &[]);
            pass.set_vertex_buffer(0, layer.vertex_buffer.slice(..));
            pass.draw(0..6, 0..1);
        }
    }
}

/// Stable FNV-1a digest of overlay images (rect, radius, dims and pixels).
pub(crate) fn ui_images_digest(images: &[UiImage]) -> u64 {
    let mut state: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |state: &mut u64, value: u32| {
        for byte in value.to_le_bytes() {
            *state ^= u64::from(byte);
            *state = state.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    let mix_f32 = |state: &mut u64, value: f32| mix(state, value.to_bits());
    mix(&mut state, images.len() as u32);
    for image in images {
        for value in image.rect_px {
            mix_f32(&mut state, value);
        }
        mix_f32(&mut state, image.corner_radius_px);
        mix(&mut state, image.width);
        mix(&mut state, image.height);
        for byte in &image.rgba8 {
            state ^= u64::from(*byte);
            state = state.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> UiImage {
        UiImage {
            rect_px: [10.0, 20.0, 30.0, 40.0],
            corner_radius_px: 4.0,
            width: 2,
            height: 2,
            rgba8: vec![255; 16],
        }
    }

    #[test]
    fn overlay_digest_changes_with_pixels_rect_and_radius() {
        let base = image();
        let digest = ui_images_digest(std::slice::from_ref(&base));
        assert_eq!(digest, ui_images_digest(std::slice::from_ref(&base)));
        let mut moved = base.clone();
        moved.rect_px[0] += 1.0;
        assert_ne!(digest, ui_images_digest(&[moved]));
        let mut rounded = base.clone();
        rounded.corner_radius_px = 8.0;
        assert_ne!(digest, ui_images_digest(&[rounded]));
        let mut recolored = base.clone();
        recolored.rgba8[0] = 0;
        assert_ne!(digest, ui_images_digest(&[recolored]));
        assert_ne!(digest, ui_images_digest(&[base.clone(), base]));
    }
}
