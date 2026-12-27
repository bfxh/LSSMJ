//! Minimal winit + `lssmj-surface` smoke test.
//!
//! Run with:
//! `cargo run --example window --release`
//!
//! It opens a window, submits animated `SceneFrame`s, resizes with the window,
//! and prints a frame count + draw-list hash every 60 frames. `Esc` or closing
//! the window exits.

use std::sync::Arc;
use std::time::Instant;

use lssmj_surface::SurfaceBackend;
use lssmj_view::{
    AssetId, CameraState, EntityId, FrameId, InstanceView, SceneFrame, UiItem, ViewBackend,
    ViewSnapshot,
};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

struct App {
    instance: Option<wgpu::Instance>,
    window: Option<Arc<Window>>,
    backend: Option<SurfaceBackend>,
    frame_id: u64,
    started: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            instance: None,
            window: None,
            backend: None,
            frame_id: 0,
            started: Instant::now(),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.backend.is_some() {
            return;
        }
        let window = Arc::new(
            event_loop
                .create_window(Window::default_attributes().with_title("lssmj-surface"))
                .expect("create window"),
        );
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            eprintln!("skip: zero-sized window");
            event_loop.exit();
            return;
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(window.clone()),
        ));
        let surface = instance
            .create_surface(window.clone())
            .expect("create surface");
        let backend = SurfaceBackend::new(&instance, surface, size.width, size.height)
            .expect("create surface backend");
        println!(
            "surface: {}x{} {:?} on {}",
            backend.width(),
            backend.height(),
            backend.format(),
            backend.adapter_name()
        );
        self.instance = Some(instance);
        self.window = Some(window);
        self.backend = Some(backend);
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    if let Some(backend) = self.backend.as_mut() {
                        backend.resize(size.width, size.height);
                        println!("resize: {}x{}", backend.width(), backend.height());
                    }
                    if let Some(window) = self.window.as_ref() {
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key: Key::Named(NamedKey::Escape),
                        state: ElementState::Pressed,
                        ..
                    },
                ..
            } => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                let Some(backend) = self.backend.as_mut() else {
                    return;
                };
                self.frame_id += 1;
                let frame = scene_frame(self.frame_id);
                match backend.submit(&frame) {
                    Ok(output) => {
                        if self.frame_id.is_multiple_of(60) {
                            let elapsed = self.started.elapsed().as_secs_f32();
                            println!(
                                "frames={} {:.1}s hash={:016x} hits={}",
                                self.frame_id,
                                elapsed,
                                output.pixels_hash,
                                output.hits.len()
                            );
                        }
                    }
                    Err(error) => {
                        eprintln!("present skipped at frame {}: {error}", self.frame_id);
                    }
                }
                if self.frame_id == 60
                    && let Some(window) = self.window.as_ref()
                {
                    let _ = window.request_inner_size(PhysicalSize::new(1024, 768));
                }
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn scene_frame(frame_id: u64) -> SceneFrame {
    let t = frame_id as f32 / 60.0;
    SceneFrame {
        frame_id,
        snapshot: ViewSnapshot {
            tick: frame_id,
            frame_id: FrameId::new(frame_id),
            camera: CameraState {
                frame: FrameId::new(frame_id),
                yaw_deg: 0.0,
                pitch_deg: 0.0,
                fov_y_deg: 60.0,
                near_m: 0.1,
                far_m: 1_000.0,
            },
            instances: vec![InstanceView {
                id: EntityId::new(1),
                asset: AssetId::new(1),
                transform_m: [t.sin() * 3.0, 0.0, 10.0],
                prev_transform_m: None,
                rotation: None,
                prev_rotation: None,
                shape: None,
                flags: 0,
            }],
        },
        alpha: 0.5,
        clear_rgba: [0.05, 0.05, 0.08, 1.0],
        ui: vec![UiItem {
            id: 1,
            rect: [8.0, 8.0, 120.0, 32.0],
        }],
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("create event loop");
    let mut app = App::new();
    event_loop.run_app(&mut app).expect("run event loop");
}
