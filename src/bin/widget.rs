//! Minimal windowed aquarium widget (works on macOS).
//!
//! Run with:
//!   PC_AQUARIUM_REMOTE=user@host cargo run --bin widget
//!
//! Resize the window to ~1/4 of your screen.

use pc_aquarium::app::{Core, Options};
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
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() { return; }
        let attrs = Window::default_attributes()
            .with_title("PC Aquarium (remote)")
            .with_inner_size(winit::dpi::LogicalSize::new(960, 540))
            .with_decorations(true);
        let window = event_loop.create_window(attrs).expect("create window");
        let size = window.inner_size();
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(&window).expect("surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        })).expect("adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None)).expect("device");
        let config = surface.get_default_config(&adapter, size.width, size.height).expect("config");
        surface.configure(&device, &config);
        let gpu = pc_aquarium::gfx::Gpu { device, queue, surface, config, format: config.format };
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
        let core = Core::new(gpu, config.format, size.width, size.height, &opts);
        self.core = Some(core);
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(core) = &mut self.core {
                    core.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = (now - self.last).as_secs_f32();
                self.last = now;
                if let Some(core) = &mut self.core {
                    core.tick(dt);
                    if let Some(window) = &self.window {
                        let frame = core.gpu.surface.get_current_texture().expect("frame");
                        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
                        core.render(&view);
                        frame.present();
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button, .. } => {
                // simple feed/startle on click; full mouse tracking can be added later
                if let Some(core) = &mut self.core {
                    core.click(480.0, 270.0, button == MouseButton::Right);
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
    let mut app = App { window: None, core: None, last: Instant::now() };
    event_loop.run_app(&mut app).expect("run");
}
