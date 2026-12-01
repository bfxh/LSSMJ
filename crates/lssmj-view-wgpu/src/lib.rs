//! D-03 wgpu 30 headless backend.
//!
//! It consumes the LSSMJ `lssmj-view` contract, draws the same integer quad
//! list as `lssmj-view-cpu`, reads back the RGBA target and hashes the
//! unpadded pixels. The CPU backend is the pixel-level reference.

#![forbid(unsafe_code)]

use bytemuck::{Pod, Zeroable};
use lssmj_view::{FrameOutput, InputEvent, SceneFrame, ViewBackend, ViewError};
use lssmj_view_cpu::{DrawQuad, build_draw_list, clear_rgba_u8, hash_rgba, hits_for};
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 2],
    color: [u8; 4],
}

pub struct WgpuBackend {
    width: u32,
    height: u32,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
    bytes_per_row: u32,
    inputs: Vec<InputEvent>,
    adapter_name: String,
}

impl WgpuBackend {
    pub fn new(width: u32, height: u32) -> Self {
        Self::try_new(width, height).expect("no wgpu adapter for lssmj-view-wgpu")
    }

    pub fn try_new(width: u32, height: u32) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err("viewport must be non-zero".to_owned());
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .map_err(|error| format!("request_adapter: {error:?}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("lssmj-view-wgpu"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|error| format!("request_device: {error:?}"))?;

        let shader = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lssmj-view-wgpu-layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Unorm8x4,
                    offset: 8,
                    shader_location: 1,
                },
            ],
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lssmj-view-wgpu-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(vertex_layout)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lssmj-view-wgpu-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let unpadded = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let bytes_per_row = unpadded.div_ceil(align) * align;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lssmj-view-wgpu-readback"),
            size: u64::from(bytes_per_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Ok(Self {
            width,
            height,
            device,
            queue,
            pipeline,
            texture,
            view,
            readback,
            bytes_per_row,
            inputs: Vec::new(),
            adapter_name: adapter.get_info().name,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    pub fn with_inputs(mut self, inputs: Vec<InputEvent>) -> Self {
        self.inputs = inputs;
        self
    }

    fn render_pixels(&self, frame: &SceneFrame) -> Result<Vec<u8>, ViewError> {
        let quads = build_draw_list(frame, self.width, self.height);
        let vertices = quads_to_vertices(&quads, self.width, self.height);
        let clear = clear_rgba_u8(frame.clear_rgba);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("lssmj-view-wgpu-encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lssmj-view-wgpu-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(clear[0]) / 255.0,
                            g: f64::from(clear[1]) / 255.0,
                            b: f64::from(clear[2]) / 255.0,
                            a: f64::from(clear[3]) / 255.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if !vertices.is_empty() {
                let buffer = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("lssmj-view-wgpu-vertices"),
                        contents: bytemuck::cast_slice(&vertices),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..vertices.len() as u32, 0..1);
            }
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);

        let slice = self.readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| ViewError::Backend(format!("poll: {error}")))?;
        let data = slice
            .get_mapped_range()
            .map_err(|error| ViewError::Backend(format!("map: {error}")))?;
        let mut pixels = Vec::with_capacity((self.width as usize) * (self.height as usize) * 4);
        for row in 0..self.height {
            let start = (row as usize) * (self.bytes_per_row as usize);
            let end = start + (self.width as usize) * 4;
            pixels.extend_from_slice(&data[start..end]);
        }
        drop(data);
        self.readback.unmap();
        Ok(pixels)
    }
}

impl ViewBackend for WgpuBackend {
    fn submit(&mut self, frame: &SceneFrame) -> Result<FrameOutput, ViewError> {
        frame.validate()?;
        let pixels = self.render_pixels(frame)?;
        Ok(FrameOutput {
            frame_id: frame.frame_id,
            width: self.width,
            height: self.height,
            pixels_hash: hash_rgba(self.width, self.height, &pixels),
            hits: hits_for(frame, self.width, self.height),
        })
    }

    fn drain_input(&mut self) -> Vec<InputEvent> {
        std::mem::take(&mut self.inputs)
    }
}

fn quads_to_vertices(quads: &[DrawQuad], width: u32, height: u32) -> Vec<Vertex> {
    let mut vertices = Vec::with_capacity(quads.len() * 6);
    for quad in quads {
        let x0 = ndc_x(quad.x0, width);
        let x1 = ndc_x(quad.x1, width);
        let y0 = ndc_y(quad.y0, height);
        let y1 = ndc_y(quad.y1, height);
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y0], [x1, y1], [x0, y1]];
        for pos in corners {
            vertices.push(Vertex {
                pos,
                color: quad.rgba,
            });
        }
    }
    vertices
}

fn ndc_x(x: u32, width: u32) -> f32 {
    (x as f32 / width as f32) * 2.0 - 1.0
}

fn ndc_y(y: u32, height: u32) -> f32 {
    1.0 - (y as f32 / height as f32) * 2.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use lssmj_view::{
        AssetId, CameraState, EntityId, FrameId, InstanceView, SceneFrame, UiItem, ViewSnapshot,
    };
    use lssmj_view_cpu::CpuBackend;

    fn frame() -> SceneFrame {
        SceneFrame {
            frame_id: 0,
            snapshot: ViewSnapshot {
                tick: 1,
                frame_id: FrameId::new(3),
                camera: CameraState {
                    frame: FrameId::new(3),
                    yaw_deg: 0.0,
                    pitch_deg: 0.0,
                    fov_y_deg: 60.0,
                    near_m: 0.1,
                    far_m: 1_000.0,
                },
                instances: vec![InstanceView {
                    id: EntityId::new(9),
                    asset: AssetId::new(7),
                    transform_m: [0.0, 0.0, 10.0],
                    prev_transform_m: Some([0.0, 0.0, 11.0]),
                    flags: 0,
                }],
            },
            alpha: 0.5,
            clear_rgba: [0.2, 0.4, 0.6, 1.0],
            ui: vec![UiItem {
                id: 5,
                rect: [2.0, 2.0, 12.0, 8.0],
            }],
        }
    }

    #[test]
    fn cpu_reference_is_deterministic() {
        let mut backend = CpuBackend::new(32, 32).unwrap();
        let first = backend.submit(&frame()).unwrap();
        let second = backend.submit(&frame()).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.hits.len(), 1);
    }

    #[test]
    fn wgpu_matches_cpu_on_same_scene() {
        let Ok(mut gpu) = WgpuBackend::try_new(32, 32) else {
            eprintln!("skip: no wgpu adapter");
            return;
        };
        let mut cpu = CpuBackend::new(32, 32).unwrap();
        let expected = cpu.submit(&frame()).unwrap();
        let actual = gpu.submit(&frame()).unwrap();
        assert_eq!(actual.pixels_hash, expected.pixels_hash);
        assert_eq!(actual.hits, expected.hits);
    }

    #[test]
    fn wgpu_is_deterministic_on_same_adapter() {
        let Ok(mut gpu) = WgpuBackend::try_new(32, 32) else {
            eprintln!("skip: no wgpu adapter");
            return;
        };
        let first = gpu.submit(&frame()).unwrap();
        let second = gpu.submit(&frame()).unwrap();
        assert_eq!(first, second);
    }
}
