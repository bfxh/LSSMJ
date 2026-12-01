//! D-03 display-surface backend.
//!
//! Owns the wgpu surface / swapchain / resize / present path. The caller owns
//! the platform window and creates `wgpu::Surface<'static>` from it; this
//! crate does not depend on winit.
//!
//! `FrameOutput::pixels_hash` on this path is a **draw-list hash**, not a
//! readback pixel hash (surface textures are not generally readable). Use
//! `lssmj-view-wgpu` for pixel-level golden comparisons.

#![forbid(unsafe_code)]

use bytemuck::{Pod, Zeroable};
use lssmj_view::{FrameOutput, InputEvent, SceneFrame, ViewBackend, ViewError};
use lssmj_view_cpu::{DrawQuad, build_draw_list, clear_rgba_u8, hash_draw_list, hits_for};
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 2],
    color: [u8; 4],
}

#[derive(Default)]
struct InputQueue {
    events: Vec<InputEvent>,
}

impl InputQueue {
    fn push(&mut self, event: InputEvent) {
        self.events.push(event);
    }

    fn drain(&mut self) -> Vec<InputEvent> {
        std::mem::take(&mut self.events)
    }
}

pub struct SurfaceBackend {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    inputs: InputQueue,
    adapter_name: String,
}

impl SurfaceBackend {
    /// `surface` must come from the same `instance` and be `'static` (usually
    /// an `Arc<Window>`).
    pub fn new(
        instance: &wgpu::Instance,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err("surface size must be non-zero".to_owned());
        }
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..wgpu::RequestAdapterOptions::default()
        }))
        .map_err(|error| format!("request_adapter: {error:?}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("lssmj-surface"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|error| format!("request_device: {error:?}"))?;

        let caps = surface.get_capabilities(&adapter);
        let format = preferred_format(&caps.formats)
            .ok_or_else(|| "surface reports no formats".to_owned())?;
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
            wgpu::PresentMode::Fifo
        } else {
            caps.present_modes
                .first()
                .copied()
                .unwrap_or(wgpu::PresentMode::Fifo)
        };
        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: Vec::new(),
        };
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lssmj-surface-layout"),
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
            label: Some("lssmj-surface-pipeline"),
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
                    format: config.format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        Ok(Self {
            surface,
            config,
            device,
            queue,
            pipeline,
            inputs: InputQueue::default(),
            adapter_name: adapter.get_info().name,
        })
    }

    pub fn width(&self) -> u32 {
        self.config.width
    }

    pub fn height(&self) -> u32 {
        self.config.height
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    pub fn with_inputs(mut self, inputs: Vec<InputEvent>) -> Self {
        self.inputs = InputQueue { events: inputs };
        self
    }

    /// Platform shell pushes routed input events; the engine drains them via
    /// `ViewBackend::drain_input` on its next frame.
    pub fn push_input(&mut self, event: InputEvent) {
        self.inputs.push(event);
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    fn render_surface(&mut self, frame: &SceneFrame) -> Result<(), ViewError> {
        let surface_texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
            wgpu::CurrentSurfaceTexture::Timeout => {
                return Err(ViewError::Backend("surface timeout".to_owned()));
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                return Err(ViewError::Backend("surface occluded".to_owned()));
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Err(ViewError::Backend(
                    "surface outdated; reconfigured".to_owned(),
                ));
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return Err(ViewError::Backend(
                    "surface lost; recreate instance/surface".to_owned(),
                ));
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(ViewError::Backend("surface validation error".to_owned()));
            }
        };
        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let quads = build_draw_list(frame, self.config.width, self.config.height);
        let vertices = quads_to_vertices(&quads, self.config.width, self.config.height);
        let clear = clear_rgba_u8(frame.clear_rgba);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("lssmj-surface-encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lssmj-surface-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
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
                        label: Some("lssmj-surface-vertices"),
                        contents: bytemuck::cast_slice(&vertices),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..vertices.len() as u32, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(surface_texture);
        Ok(())
    }
}

impl ViewBackend for SurfaceBackend {
    fn submit(&mut self, frame: &SceneFrame) -> Result<FrameOutput, ViewError> {
        frame.validate()?;
        self.render_surface(frame)?;
        Ok(FrameOutput {
            frame_id: frame.frame_id,
            width: self.config.width,
            height: self.config.height,
            // Surface textures are not readable; this is a draw-list hash.
            pixels_hash: hash_draw_list(frame, self.config.width, self.config.height),
            hits: hits_for(frame, self.config.width, self.config.height),
        })
    }

    fn drain_input(&mut self) -> Vec<InputEvent> {
        self.inputs.drain()
    }
}

fn preferred_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    formats
        .iter()
        .copied()
        .find(wgpu::TextureFormat::is_srgb)
        .or_else(|| formats.first().copied())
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

    fn frame() -> SceneFrame {
        SceneFrame {
            frame_id: 1,
            snapshot: ViewSnapshot {
                tick: 2,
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
                    prev_transform_m: None,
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
    fn srgb_format_is_preferred() {
        let formats = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        ];
        assert_eq!(
            preferred_format(&formats),
            Some(wgpu::TextureFormat::Rgba8UnormSrgb)
        );
        assert_eq!(preferred_format(&[]), None);
    }

    #[test]
    fn draw_list_hash_is_deterministic_and_scene_sensitive() {
        let scene = frame();
        let first = hash_draw_list(&scene, 32, 32);
        let second = hash_draw_list(&scene, 32, 32);
        assert_eq!(first, second);
        let mut changed = scene.clone();
        changed.ui[0].rect[0] += 1.0;
        assert_ne!(hash_draw_list(&changed, 32, 32), first);
    }

    #[test]
    fn input_queue_drains_once() {
        let mut queue = InputQueue::default();
        queue.push(InputEvent {
            frame_id: 7,
            kind: lssmj_view::InputKind::Pointer,
            hit: Some(11),
            text: Some("down".to_owned()),
        });
        let first = queue.drain();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].hit, Some(11));
        assert!(queue.drain().is_empty());
    }
}
