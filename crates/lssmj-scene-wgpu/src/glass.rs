//! Liquid Glass GPU pass: backdrop capture/blit, blur pyramid and per-panel
//! shader. Used by [`crate::SceneWgpuBackend`] when a frame carries glass
//! panels (`set_glass_ui`).

use bytemuck::{Pod, Zeroable};
use lssmj_glass::PackedGlassSurface;
use wgpu::util::DeviceExt;

use super::{create_color_target, record_fullscreen_pass};

/// Backdrop format: the composite pass writes display-linear colour here with
/// hardware sRGB encode; blit/glass shaders sample it decoded back to linear
/// and write to the surface with the same encode, so a glass frame without
/// panels is identical to the direct composite path.
pub(crate) const GLASS_BACKDROP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// Byte size of the glass globals uniform (viewport: 4 floats).
const GLASS_GLOBALS_SIZE: u64 = 16;
/// Number of blur pyramid levels (1/2, 1/4, 1/8, 1/16).
pub(crate) const GLASS_BLUR_LEVELS: usize = 4;

/// One vertex of an expanded glass panel quad. Every vertex carries the whole
/// packed panel so the fragment shader has all effect-layer parameters.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct GlassVertexGpu {
    /// Pixel position (top-left origin).
    pub pos: [f32; 2],
    /// `[center_x, center_y, half_width, half_height]`.
    pub rect: [f32; 4],
    /// `[corner_radius_px, squircle, opacity, flags]`.
    pub shape: [f32; 4],
    /// `[radius_px, saturation, brightness, contrast]`.
    pub blur: [f32; 4],
    /// `[bevel_px, thickness, ior, dispersion_px]`.
    pub lens: [f32; 4],
    /// `[falloff, luminance_adapt, tint_strength, top_line]`.
    pub lens2: [f32; 4],
    /// Linear RGBA tint.
    pub tint: [f32; 4],
    /// `[width_px, intensity, light_angle_rad, sharpness]`.
    pub rim: [f32; 4],
    /// `[r, g, b, inner_glow]`.
    pub rim_color: [f32; 4],
    /// `[offset_x, offset_y, blur_px, spread_px]`.
    pub shadow: [f32; 4],
    /// `[ambient, key, shadow_enabled, 0]`.
    pub shadow2: [f32; 4],
    /// `[grain, dither, 0, 0]`.
    pub surface: [f32; 4],
}

impl GlassVertexGpu {
    fn new(pos: [f32; 2], packed: &PackedGlassSurface) -> Self {
        let [
            rect,
            shape,
            blur,
            lens,
            lens2,
            tint,
            rim,
            rim_color,
            shadow,
            shadow2,
            surface,
        ] = packed.attributes();
        Self {
            pos,
            rect,
            shape,
            blur,
            lens,
            lens2,
            tint,
            rim,
            rim_color,
            shadow,
            shadow2,
            surface,
        }
    }
}

/// Expands every packed panel into two triangles covering the panel plus its
/// shadow margin (6 vertices per panel, in draw order).
pub(crate) fn build_glass_vertices(packed: &[PackedGlassSurface]) -> Vec<GlassVertexGpu> {
    let mut vertices = Vec::with_capacity(packed.len() * 6);
    for panel in packed {
        let margin = panel.shadow_margin_px();
        let [cx, cy, hw, hh] = panel.rect;
        let x0 = cx - hw - margin;
        let x1 = cx + hw + margin;
        let y0 = cy - hh - margin;
        let y1 = cy + hh + margin;
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y0], [x1, y1], [x0, y1]];
        for corner in corners {
            vertices.push(GlassVertexGpu::new(corner, panel));
        }
    }
    vertices
}

/// Device-lifetime glass pipelines and layouts.
pub(crate) struct GlassRenderer {
    glass_layout: wgpu::BindGroupLayout,
    downsample_layout: wgpu::BindGroupLayout,
    downsample_pipeline: wgpu::RenderPipeline,
    blit_pipeline: wgpu::RenderPipeline,
    glass_pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    globals: wgpu::Buffer,
    blur_format: wgpu::TextureFormat,
}

/// Size-dependent glass targets: backdrop, blur pyramid and their bind groups.
pub(crate) struct GlassTargets {
    pub width: u32,
    pub height: u32,
    pub backdrop_view: wgpu::TextureView,
    _backdrop: wgpu::Texture,
    blur_views: Vec<wgpu::TextureView>,
    _blur_textures: Vec<wgpu::Texture>,
    pub glass_bind_group: wgpu::BindGroup,
    downsample_bind_groups: Vec<wgpu::BindGroup>,
    _downsample_uniforms: Vec<wgpu::Buffer>,
}

impl GlassRenderer {
    pub(crate) fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        blur_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("glass.wgsl"));

        let glass_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lssmj-glass-bind-group-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(GLASS_GLOBALS_SIZE),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_layout_entry(2),
                texture_layout_entry(3),
                texture_layout_entry(4),
                texture_layout_entry(5),
                texture_layout_entry(6),
            ],
        });
        let downsample_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lssmj-glass-downsample-bind-group-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(GLASS_GLOBALS_SIZE),
                    },
                    count: None,
                },
                texture_layout_entry(8),
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let glass_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("lssmj-glass-pipeline-layout"),
                bind_group_layouts: &[Some(&glass_layout)],
                immediate_size: 0,
            });
        let downsample_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("lssmj-glass-downsample-pipeline-layout"),
                bind_group_layouts: &[Some(&downsample_layout)],
                immediate_size: 0,
            });

        let fullscreen_target = |format: wgpu::TextureFormat| {
            [Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })]
        };
        let downsample_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lssmj-glass-downsample-pipeline"),
            layout: Some(&downsample_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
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
                entry_point: Some("fs_downsample"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &fullscreen_target(blur_format),
            }),
            multiview_mask: None,
            cache: None,
        });
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lssmj-glass-blit-pipeline"),
            layout: Some(&glass_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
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
                entry_point: Some("fs_blit"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &fullscreen_target(surface_format),
            }),
            multiview_mask: None,
            cache: None,
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GlassVertexGpu>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                attr(0, wgpu::VertexFormat::Float32x2, 0),
                attr(1, wgpu::VertexFormat::Float32x4, 8),
                attr(2, wgpu::VertexFormat::Float32x4, 24),
                attr(3, wgpu::VertexFormat::Float32x4, 40),
                attr(4, wgpu::VertexFormat::Float32x4, 56),
                attr(5, wgpu::VertexFormat::Float32x4, 72),
                attr(6, wgpu::VertexFormat::Float32x4, 88),
                attr(7, wgpu::VertexFormat::Float32x4, 104),
                attr(8, wgpu::VertexFormat::Float32x4, 120),
                attr(9, wgpu::VertexFormat::Float32x4, 136),
                attr(10, wgpu::VertexFormat::Float32x4, 152),
                attr(11, wgpu::VertexFormat::Float32x4, 168),
            ],
        };
        let blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let glass_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lssmj-glass-pipeline"),
            layout: Some(&glass_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_glass"),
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
                entry_point: Some("fs_glass"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("lssmj-glass-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..wgpu::SamplerDescriptor::default()
        });
        let globals = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lssmj-glass-globals"),
            contents: bytemuck::cast_slice(&[0.0f32; 4]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        Self {
            glass_layout,
            downsample_layout,
            downsample_pipeline,
            blit_pipeline,
            glass_pipeline,
            sampler,
            globals,
            blur_format,
        }
    }

    /// Writes the viewport globals for a glass frame.
    pub(crate) fn write_globals(&self, queue: &wgpu::Queue, width: u32, height: u32) {
        let width = width.max(1) as f32;
        let height = height.max(1) as f32;
        let data = [width, height, 1.0 / width, 1.0 / height];
        queue.write_buffer(&self.globals, 0, bytemuck::cast_slice(&data));
    }

    /// Builds the backdrop and blur-pyramid targets for `width` x `height`.
    pub(crate) fn build_targets(
        &self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> GlassTargets {
        let width = width.max(1);
        let height = height.max(1);
        let backdrop = create_color_target(
            device,
            "lssmj-glass-backdrop",
            GLASS_BACKDROP_FORMAT,
            width,
            height,
        );
        let backdrop_view = backdrop.create_view(&wgpu::TextureViewDescriptor::default());

        let mut blur_textures = Vec::with_capacity(GLASS_BLUR_LEVELS);
        let mut blur_views = Vec::with_capacity(GLASS_BLUR_LEVELS);
        let mut sizes = Vec::with_capacity(GLASS_BLUR_LEVELS);
        let mut size = (width, height);
        for level in 0..GLASS_BLUR_LEVELS {
            size = ((size.0 / 2).max(1), (size.1 / 2).max(1));
            sizes.push(size);
            let texture = create_color_target(
                device,
                &format!("lssmj-glass-blur-{}", level + 1),
                self.blur_format,
                size.0,
                size.1,
            );
            blur_views.push(texture.create_view(&wgpu::TextureViewDescriptor::default()));
            blur_textures.push(texture);
        }

        let glass_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lssmj-glass-bind-group"),
            layout: &self.glass_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&backdrop_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&blur_views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&blur_views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&blur_views[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&blur_views[3]),
                },
            ],
        });

        let mut downsample_bind_groups = Vec::with_capacity(GLASS_BLUR_LEVELS);
        let mut downsample_uniforms = Vec::with_capacity(GLASS_BLUR_LEVELS);
        for level in 0..GLASS_BLUR_LEVELS {
            let (source_view, source_size) = if level == 0 {
                (&backdrop_view, (width, height))
            } else {
                (&blur_views[level - 1], sizes[level - 1])
            };
            let data = [
                1.0 / source_size.0.max(1) as f32,
                1.0 / source_size.1.max(1) as f32,
                source_size.0.max(1) as f32,
                source_size.1.max(1) as f32,
            ];
            let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("lssmj-glass-downsample-params"),
                contents: bytemuck::cast_slice(&data),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("lssmj-glass-downsample-bind-group"),
                layout: &self.downsample_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(source_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 9,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            downsample_uniforms.push(uniform);
            downsample_bind_groups.push(bind_group);
        }

        GlassTargets {
            width,
            height,
            backdrop_view,
            _backdrop: backdrop,
            blur_views,
            _blur_textures: blur_textures,
            glass_bind_group,
            downsample_bind_groups,
            _downsample_uniforms: downsample_uniforms,
        }
    }
}

fn texture_layout_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn attr(location: u32, format: wgpu::VertexFormat, offset: u64) -> wgpu::VertexAttribute {
    wgpu::VertexAttribute {
        format,
        offset,
        shader_location: location,
    }
}

/// Records the glass chain on top of an already-composited backdrop:
/// blur-pyramid downsample -> blit backdrop to the surface -> draw glass
/// panels. The caller must have recorded the frame composite into
/// `targets.backdrop_view` with `PostResources::composite_backdrop_pipeline`.
pub(crate) fn record_glass_passes(
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    renderer: &GlassRenderer,
    targets: &GlassTargets,
    vertices: &[GlassVertexGpu],
    surface_view: &wgpu::TextureView,
) {
    for (level, bind_group) in targets.downsample_bind_groups.iter().enumerate() {
        record_fullscreen_pass(
            encoder,
            "lssmj-glass-downsample-pass",
            &renderer.downsample_pipeline,
            bind_group,
            &targets.blur_views[level],
        );
    }
    record_fullscreen_pass(
        encoder,
        "lssmj-glass-blit-pass",
        &renderer.blit_pipeline,
        &targets.glass_bind_group,
        surface_view,
    );
    if vertices.is_empty() {
        return;
    }
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("lssmj-glass-vertices"),
        contents: bytemuck::cast_slice(vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("lssmj-glass-panel-pass"),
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
    pass.set_pipeline(&renderer.glass_pipeline);
    pass.set_bind_group(0, &targets.glass_bind_group, &[]);
    pass.set_vertex_buffer(0, buffer.slice(..));
    pass.draw(0..vertices.len() as u32, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use lssmj_glass::{GlassAccessibility, GlassCanvas, GlassQuality, GlassStyle, GlassSurface};

    fn canvas_with(rect: [f32; 4]) -> GlassCanvas {
        let mut canvas = GlassCanvas::new(800, 600);
        canvas.push(GlassSurface {
            id: 1,
            rect_px: rect,
            style: GlassStyle::default(),
            z: 0,
        });
        canvas
    }

    #[test]
    fn vertex_layout_matches_gpu_struct_size_and_offsets() {
        assert_eq!(std::mem::size_of::<GlassVertexGpu>(), 184);
        let offset = std::mem::offset_of!(GlassVertexGpu, surface);
        assert_eq!(offset, 168);
        assert_eq!(std::mem::offset_of!(GlassVertexGpu, pos), 0);
        assert_eq!(std::mem::offset_of!(GlassVertexGpu, rect), 8);
        assert_eq!(std::mem::offset_of!(GlassVertexGpu, shape), 24);
    }

    #[test]
    fn vertices_expand_panel_by_shadow_margin() {
        let packed = canvas_with([100.0, 50.0, 200.0, 100.0]).packed();
        assert_eq!(packed.len(), 1);
        let margin = packed[0].shadow_margin_px();
        assert!(margin > 2.0);
        let vertices = build_glass_vertices(&packed);
        assert_eq!(vertices.len(), 6);
        let min_x = vertices
            .iter()
            .map(|v| v.pos[0])
            .fold(f32::INFINITY, f32::min);
        let max_x = vertices
            .iter()
            .map(|v| v.pos[0])
            .fold(f32::NEG_INFINITY, f32::max);
        let min_y = vertices
            .iter()
            .map(|v| v.pos[1])
            .fold(f32::INFINITY, f32::min);
        let max_y = vertices
            .iter()
            .map(|v| v.pos[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert_eq!(min_x, 100.0 - margin);
        assert_eq!(max_x, 300.0 + margin);
        assert_eq!(min_y, 50.0 - margin);
        assert_eq!(max_y, 150.0 + margin);
        // Panel attributes are copied to every vertex.
        assert_eq!(vertices[0].rect, packed[0].rect);
        assert_eq!(vertices[5].surface, packed[0].surface);
    }

    #[test]
    fn multiple_panels_keep_order_and_opaque_fallback_flags() {
        let mut canvas = GlassCanvas::new(800, 600);
        let mut first = GlassSurface {
            id: 1,
            rect_px: [0.0, 0.0, 50.0, 50.0],
            style: GlassStyle::default(),
            z: 2,
        };
        first.style.shadow.enabled = false;
        canvas.push(first);
        canvas.push(GlassSurface {
            id: 2,
            rect_px: [60.0, 0.0, 50.0, 50.0],
            style: GlassStyle::default(),
            z: 1,
        });
        canvas.set_accessibility(GlassAccessibility {
            reduce_transparency: true,
            ..GlassAccessibility::default()
        });
        let packed = canvas.packed();
        assert_eq!(packed.len(), 2);
        // z=1 panel first; both panels inherit the canvas accessibility
        // override (opaque body), while only the z=2 panel has no shadow and
        // therefore keeps the minimal antialiasing margin.
        assert!(packed[0].is_opaque());
        assert!(packed[1].is_opaque());
        assert_eq!(packed[1].shadow_margin_px(), 2.0);
        assert!(packed[0].shadow_margin_px() > 2.0);
        let vertices = build_glass_vertices(&packed);
        assert_eq!(vertices.len(), 12);
        canvas.set_quality(GlassQuality::Low);
        assert_eq!(canvas.quality().level(), 0);
    }
}
