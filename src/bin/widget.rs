//! Minimal windowed aquarium widget (works on macOS).
//!
//! Run with:
//!   PC_AQUARIUM_REMOTE=user@host cargo run --bin widget --release
//!
//! Resize the window to ~1/4 of your screen.

use pc_aquarium::app::{Core, Options};
use pc_aquarium::gfx::Gpu;
use pc_aquarium::hud::Labels;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};
use std::time::Instant;

struct App {
    window: Option<Window>,
    core: Option<Core>,
    last: Instant,
    surface: Option<wgpu::Surface<'static>>,
    config: Option<wgpu::SurfaceConfiguration>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("PC Aquarium (remote)")
            .with_inner_size(winit::dpi::LogicalSize::new(960, 540))
            .with_decorations(true);
        let window = event_loop.create_window(attrs).expect("create window");
        let size = window.inner_size();

        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone()).expect("surface");
        // Leak the surface so it can be 'static (simplest for this widget)
        let surface: wgpu::Surface<'static> = unsafe { std::mem::transmute(surface) };

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .expect("adapter");

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
            .expect("device");

        let caps = surface.get_capabilities(&adapter);
        let format = caps.formats[0];
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let gpu = Gpu {
            adapter,
            device,
            queue,
            lost: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            errors: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };

        let opts = Options {
            demo: false,
            hour: None,
            tod: None,
            labels: Labels::Big,
            panel: true,
            help: true,
            scale: None,
            ui_scale: None,
            seed: 20261208,
        };

        let core = Core::new(gpu, format, size.width, size.height, &opts);
        self.core = Some(core);
        self.window = Some(window);
        self.surface = Some(surface);
        self.config = Some(config);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let (Some(core), Some(surface), Some(config)) = (&mut self.core, &self.surface, &mut self.config) {
                    config.width = size.width.max(1);
                    config.height = size.height.max(1);
                    surface.configure(&core.gpu.device, config);
                    core.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = (now - self.last).as_secs_f32().min(0.1);
                self.last = now;
                if let (Some(core), Some(surface), Some(window)) = (&mut self.core, &self.surface, &self.window) {
                    core.tick(dt);
                    match surface.get_current_texture() {
                        Ok(frame) => {
                            let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
                            core.render(&view);
                            frame.present();
                        }
                        Err(_) => {}
                    }
                    window.request_redraw();
                }
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button, .. } => {
                if let Some(core) = &mut self.core {
                    let (w, h) = core.out_size();
                    core.click(w as f32 / 2.0, h as f32 / 2.0, button == MouseButton::Right);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App {
        window: None,
        core: None,
        last: Instant::now(),
        surface: None,
        config: None,
    };
    event_loop.run_app(&mut app).expect("run");
}
