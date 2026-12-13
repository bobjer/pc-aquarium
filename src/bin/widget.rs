//! Desktop aquarium widget (macOS desktop-widget style: borderless, rounded corners,
//! pinned to desktop level behind normal windows, draggable and resizable).
//!
//! Run with:
//!   cargo run --bin widget --release -- --config path/to/widget.yaml
//! (default config: ~/.config/pc-aquarium/widget.yaml, created on first start; see
//! examples/widget.yaml). `PC_AQUARIUM_REMOTE=user@host` still adds one SSH host.

use pc_aquarium::app::{Core, Options};
use pc_aquarium::gfx::Gpu;
use pc_aquarium::hud::Labels;
use pc_aquarium::lang::Msg;
use pc_aquarium::sys::config::{self, WidgetConfig};
use pc_aquarium::sys::remote::RemoteConfig;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

#[cfg(target_os = "macos")]
mod macos {
    use objc2::encode::{Encode, Encoding};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use std::ffi::c_void;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    #[cfg(target_pointer_width = "32")]
    type CGFloat = f32;
    #[cfg(target_pointer_width = "64")]
    type CGFloat = f64;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSPoint {
        x: CGFloat,
        y: CGFloat,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSSize {
        width: CGFloat,
        height: CGFloat,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSRect {
        origin: NSPoint,
        size: NSSize,
    }

    // SAFETY: `repr(C)` CGPoint/CGSize/CGRect layout; encoding matches AppKit.
    unsafe impl Encode for NSPoint {
        const ENCODING: Encoding =
            Encoding::Struct("CGPoint", &[CGFloat::ENCODING, CGFloat::ENCODING]);
    }
    unsafe impl Encode for NSSize {
        const ENCODING: Encoding =
            Encoding::Struct("CGSize", &[CGFloat::ENCODING, CGFloat::ENCODING]);
    }
    unsafe impl Encode for NSRect {
        const ENCODING: Encoding =
            Encoding::Struct("CGRect", &[NSPoint::ENCODING, NSSize::ENCODING]);
    }

    extern "C" {
        fn CGWindowLevelForKey(key: i32) -> i32;
        fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> *const c_void;
        fn CFRelease(cf: *const c_void);
        fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
    }

    // kCGDesktopIconWindowLevelKey from CGWindowLevel.h
    const K_CG_DESKTOP_ICON_WINDOW_LEVEL_KEY: i32 = 18;
    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ABOVE_WINDOW: u32 = 1 << 1;
    const K_CG_WINDOW_LIST_OPTION_INCLUDING_WINDOW: u32 = 1 << 3;
    const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
    const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
    const CORNER_RADIUS: f64 = 22.0;

    fn ns_view(window: &Window) -> Option<*mut AnyObject> {
        let handle = window.window_handle().ok()?;
        match handle.as_raw() {
            RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr() as *mut AnyObject),
            _ => None,
        }
    }

    /// Configures the NSWindow + CALayer to look and behave like a native macOS desktop widget:
    /// - Pinned to desktop level (just above desktop icons, behind all regular app windows)
    /// - Visible across all Spaces, stationary in Mission Control, excluded from Cmd+Tab
    /// - Continuous squircle rounded corners, subtle glass border, rounded drop shadow
    pub fn configure_desktop_widget(window: &Window) {
        let Some(view) = ns_view(window) else { return };
        unsafe {
            let ns_window: *mut AnyObject = msg_send![view, window];
            if !ns_window.is_null() {
                let _: () = msg_send![ns_window, setOpaque: false];
                let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
                let _: () = msg_send![ns_window, setBackgroundColor: clear];
                let _: () = msg_send![ns_window, setHasShadow: true];
                let _: () = msg_send![ns_window, setAcceptsMouseMovedEvents: true];

                // Desktop widget level: above desktop icons, below normal app windows.
                let level = CGWindowLevelForKey(K_CG_DESKTOP_ICON_WINDOW_LEVEL_KEY) as isize + 1;
                let _: () = msg_send![ns_window, setLevel: level];

                // CanJoinAllSpaces (1 << 0) | Stationary (1 << 4) | IgnoresCycle (1 << 6)
                let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6);
                let _: () = msg_send![ns_window, setCollectionBehavior: behavior];
            }

            let _: () = msg_send![view, setWantsLayer: true];
            let layer: *mut AnyObject = msg_send![view, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setCornerRadius: CORNER_RADIUS];
                let _: () = msg_send![layer, setMasksToBounds: true];

                let continuous: *mut AnyObject =
                    msg_send![class!(NSString), stringWithUTF8String: c"continuous".as_ptr()];
                let _: () = msg_send![layer, setCornerCurve: continuous];

                let border_ns: *mut AnyObject =
                    msg_send![class!(NSColor), colorWithWhite: 1.0f64, alpha: 0.20f64];
                let border_cg: *mut c_void = msg_send![border_ns, CGColor];
                let _: () = msg_send![layer, setBorderWidth: 1.0f64];
                let _: () = msg_send![layer, setBorderColor: border_cg];
            }

            if !ns_window.is_null() {
                let _: () = msg_send![ns_window, invalidateShadow];
            }
        }
    }

    pub fn invalidate_shadow(window: &Window) {
        let Some(view) = ns_view(window) else { return };
        unsafe {
            let ns_window: *mut AnyObject = msg_send![view, window];
            if !ns_window.is_null() {
                let _: () = msg_send![ns_window, invalidateShadow];
            }
        }
    }

    unsafe fn ns_string(s: &std::ffi::CStr) -> *mut AnyObject {
        msg_send![class!(NSString), stringWithUTF8String: s.as_ptr()]
    }

    unsafe fn dict_f64(dict: *mut AnyObject, key: &std::ffi::CStr) -> Option<f64> {
        let k = ns_string(key);
        let val: *mut AnyObject = msg_send![dict, objectForKey: k];
        if val.is_null() {
            return None;
        }
        let n: f64 = msg_send![val, doubleValue];
        Some(n)
    }

    unsafe fn dict_bounds(dict: *mut AnyObject) -> Option<(f64, f64, f64, f64)> {
        let k = ns_string(c"kCGWindowBounds");
        let bounds: *mut AnyObject = msg_send![dict, objectForKey: k];
        if bounds.is_null() {
            return None;
        }
        Some((
            dict_f64(bounds, c"X")?,
            dict_f64(bounds, c"Y")?,
            dict_f64(bounds, c"Width")?,
            dict_f64(bounds, c"Height")?,
        ))
    }

    fn rects_intersect(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
        let pad = 4.0;
        a.0 + pad < b.0 + b.2
            && a.0 + a.2 - pad > b.0
            && a.1 + pad < b.1 + b.3
            && a.1 + a.3 - pad > b.1
    }

    /// Returns true if any normal-layer (`layer == 0`) on-screen window currently overlaps
    /// our desktop widget.
    pub fn is_covered_by_windows(window: &Window) -> bool {
        let Some(view) = ns_view(window) else {
            return false;
        };
        unsafe {
            let ns_window: *mut AnyObject = msg_send![view, window];
            if ns_window.is_null() {
                return false;
            }
            let our_num: isize = msg_send![ns_window, windowNumber];
            if our_num <= 0 {
                return false;
            }
            let our_id = our_num as u32;

            // Fetch our own bounds in Quartz screen coordinates.
            let self_arr =
                CGWindowListCopyWindowInfo(K_CG_WINDOW_LIST_OPTION_INCLUDING_WINDOW, our_id);
            if self_arr.is_null() {
                return false;
            }
            let self_count: usize = msg_send![self_arr as *mut AnyObject, count];
            let our_bounds = if self_count > 0 {
                let d: *mut AnyObject =
                    msg_send![self_arr as *mut AnyObject, objectAtIndex: 0usize];
                dict_bounds(d)
            } else {
                None
            };
            CFRelease(self_arr);
            let Some(our_bounds) = our_bounds else {
                return false;
            };

            // Check all on-screen windows above us.
            let arr = CGWindowListCopyWindowInfo(
                K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ABOVE_WINDOW
                    | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
                our_id,
            );
            if arr.is_null() {
                return false;
            }
            let count: usize = msg_send![arr as *mut AnyObject, count];
            let mut covered = false;
            for i in 0..count {
                let d: *mut AnyObject = msg_send![arr as *mut AnyObject, objectAtIndex: i];
                if d.is_null() {
                    continue;
                }
                let layer = dict_f64(d, c"kCGWindowLayer").unwrap_or(-1.0) as i32;
                if layer != 0 {
                    continue;
                }
                let alpha = dict_f64(d, c"kCGWindowAlpha").unwrap_or(1.0);
                if alpha <= 0.01 {
                    continue;
                }
                if let Some(b) = dict_bounds(d) {
                    if b.2 >= 50.0 && b.3 >= 50.0 && rects_intersect(our_bounds, b) {
                        covered = true;
                        break;
                    }
                }
            }
            CFRelease(arr);
            covered
        }
    }

    /// True when the global mouse location's frontmost window is this desktop widget.
    /// CursorLeft is not always delivered (and the widget sits behind apps), so hover
    /// must not keep a last-known point once the pointer is over something else.
    pub fn pointer_hits_widget(window: &Window) -> bool {
        let Some(view) = ns_view(window) else {
            return true;
        };
        unsafe {
            let ns_window: *mut AnyObject = msg_send![view, window];
            if ns_window.is_null() {
                return true;
            }
            let our_num: isize = msg_send![ns_window, windowNumber];
            if our_num <= 0 {
                return true;
            }
            let pt: NSPoint = msg_send![class!(NSEvent), mouseLocation];
            let frame: NSRect = msg_send![ns_window, frame];
            let inside = pt.x >= frame.origin.x
                && pt.x < frame.origin.x + frame.size.width
                && pt.y >= frame.origin.y
                && pt.y < frame.origin.y + frame.size.height;
            if !inside {
                return false;
            }
            let hit: isize = msg_send![
                class!(NSWindow),
                windowNumberAtPoint: pt,
                belowWindowWithWindowNumber: 0isize
            ];
            // Desktop-level windows are sometimes omitted from the hit; `0` then still
            // means "nothing in front of us at this point".
            hit <= 0 || hit == our_num
        }
    }

    /// Triggers native macOS "Show Desktop" (slides all normal windows aside to screen edges;
    /// clicking any slid-aside window restores them natively).
    pub fn reveal_desktop() {
        unsafe {
            let sym = dlsym(RTLD_DEFAULT, c"CoreDockSendNotification".as_ptr());
            if sym.is_null() {
                return;
            }
            let send: unsafe extern "C" fn(*const c_void, *mut c_void) -> i32 =
                std::mem::transmute(sym);
            let notif = ns_string(c"com.apple.showdesktop.awake");
            let _ = send(notif as *const c_void, std::ptr::null_mut());
        }
    }
}

/// UI changes are written to the YAML file this long after the last change.
const SAVE_DELAY: Duration = Duration::from_millis(1500);
/// Active frame rate is kept this long after the last input.
const ACTIVE_HOLD: Duration = Duration::from_secs(3);

struct App {
    extra_host: Option<RemoteConfig>,
    config: WidgetConfig,
    config_path: PathBuf,
    /// Time of the last unsaved UI change (window moved/resized, panel toggled).
    dirty_since: Option<Instant>,
    frame_dur: Duration,
    /// Frame time while nothing happens (no hover/input for `ACTIVE_HOLD`).
    idle_dur: Duration,
    /// Last pointer/keyboard activity.
    last_input: Instant,
    next_frame: Instant,
    /// Fully hidden behind other windows: nothing is rendered.
    occluded: bool,
    window: Option<Arc<Window>>,
    core: Option<Core>,
    last: Instant,
    surface: Option<wgpu::Surface<'static>>,
    config_gpu: Option<wgpu::SurfaceConfiguration>,
    left_down: Option<(f32, f32)>,
    dragging: bool,
}

impl App {
    /// Active rate while hovered or shortly after input, else the idle rate.
    fn current_frame_dur(&self) -> Duration {
        // CursorLeft is not always delivered (e.g. synthetic moves), so also check the bounds.
        let hovered = match (&self.window, self.core.as_ref().and_then(|c| c.cursor)) {
            (Some(w), Some((x, y))) => {
                let size = w.inner_size();
                x >= 0.0 && y >= 0.0 && x < size.width as f32 && y < size.height as f32
            }
            _ => false,
        };
        if hovered || self.last_input.elapsed() < ACTIVE_HOLD {
            self.frame_dur
        } else {
            self.idle_dur
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty_since.get_or_insert_with(Instant::now);
    }

    /// Copies the live window/panel state into the config and writes the file.
    fn save(&mut self) {
        self.dirty_since = None;
        if let (Some(window), Some(core)) = (&self.window, &self.core) {
            let scale = window.scale_factor();
            let st = &mut self.config.state;
            let size = window.inner_size().to_logical::<f64>(scale);
            (st.width, st.height) = (size.width.round(), size.height.round());
            if let Ok(pos) = window.outer_position() {
                let pos = pos.to_logical::<f64>(scale);
                (st.x, st.y) = (Some(pos.x.round()), Some(pos.y.round()));
            }
            (st.panel, st.table) = (core.hud.panel, core.hud.table);
        }
        if let Err(e) = self.config.save_state(&self.config_path) {
            eprintln!("cannot save {}: {e}", self.config_path.display());
        }
    }

    fn in_resize_corner(window: &Window, x: f32, y: f32) -> bool {
        let size = window.inner_size();
        let margin = 22.0 * window.scale_factor() as f32;
        x >= size.width as f32 - margin && y >= size.height as f32 - margin
    }

    /// Drop hover when the pointer left the widget (CursorLeft is not always delivered).
    fn drop_cursor_if_pointer_left(window: &Window, core: &mut Core) {
        let Some((x, y)) = core.cursor else { return };
        let size = window.inner_size();
        let inside = x >= 0.0 && y >= 0.0 && x < size.width as f32 && y < size.height as f32;
        #[cfg(target_os = "macos")]
        let over_us = macos::pointer_hits_widget(window);
        #[cfg(not(target_os = "macos"))]
        let over_us = true;
        if !inside || !over_us {
            core.cursor = None;
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let st = &self.config.state;
        let attrs = Window::default_attributes()
            .with_title("PC Aquarium")
            .with_inner_size(LogicalSize::new(st.width.max(280.0), st.height.max(180.0)))
            .with_min_inner_size(LogicalSize::new(280.0, 180.0))
            .with_position(LogicalPosition::new(
                st.x.unwrap_or(40.0),
                st.y.unwrap_or(60.0),
            ))
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(true);
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        let size = window.inner_size();

        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone()).expect("surface");

        #[cfg(target_os = "macos")]
        macos::configure_desktop_widget(&window);

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .expect("adapter");

        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
                .expect("device");

        let caps = surface.get_capabilities(&adapter);
        let format = caps.formats[0];
        let alpha_mode = if caps
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::PostMultiplied)
        {
            wgpu::CompositeAlphaMode::PostMultiplied
        } else if caps
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
        {
            wgpu::CompositeAlphaMode::PreMultiplied
        } else {
            caps.alpha_modes[0]
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let gpu = Gpu {
            adapter,
            device,
            queue,
            lost: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            errors: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };

        let ui_scale = (window.scale_factor() as f32 * 0.75).clamp(0.75, 2.0);
        let opts = Options {
            demo: false,
            hour: None,
            tod: None,
            labels: Labels::Big,
            panel: st.panel,
            help: false,
            scale: None,
            ui_scale: Some(ui_scale),
            seed: 20261208,
            sources: {
                let mut s = self.config.sources();
                s.hosts.extend(self.extra_host.clone());
                s
            },
        };

        let mut core = Core::new(gpu, format, size.width, size.height, &opts);
        core.hud.table = st.table;
        core.start_disk(&self.config.disk);
        self.core = Some(core);
        self.window = Some(window);
        self.surface = Some(surface);
        self.config_gpu = Some(config);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::CursorEntered { .. }
                | WindowEvent::CursorLeft { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::KeyboardInput { .. }
        ) {
            self.last_input = Instant::now();
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Occluded(hidden) => {
                self.occluded = hidden;
                if hidden {
                    if let Some(core) = &mut self.core {
                        core.cursor = None;
                    }
                }
                self.last = Instant::now();
            }
            WindowEvent::Moved(_) => self.mark_dirty(),
            WindowEvent::Resized(size) => {
                self.mark_dirty();
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
                if let (Some(core), Some(surface), Some(config)) =
                    (&mut self.core, &self.surface, &mut self.config_gpu)
                {
                    config.width = size.width.max(1);
                    config.height = size.height.max(1);
                    surface.configure(&core.gpu.device, config);
                    core.resize(size.width, size.height);
                }
                #[cfg(target_os = "macos")]
                if let Some(window) = &self.window {
                    macos::invalidate_shadow(window);
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(core) = &mut self.core {
                    core.ui_scale = (scale_factor as f32 * 0.75).clamp(0.75, 2.0);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(window) = self.window.clone() {
                    if let Some(core) = &mut self.core {
                        Self::drop_cursor_if_pointer_left(&window, core);
                    }
                }
                let now = Instant::now();
                let dt = (now - self.last).as_secs_f32().min(0.1);
                self.last = now;
                self.next_frame = now + self.current_frame_dur();
                if let (Some(core), Some(surface), Some(config)) =
                    (&mut self.core, &self.surface, &self.config_gpu)
                {
                    core.tick(dt);
                    if let Some(h) = core.take_disk_history() {
                        self.config.disk.history = h;
                        self.dirty_since.get_or_insert_with(Instant::now);
                    }
                    match surface.get_current_texture() {
                        Ok(frame) => {
                            let view = frame
                                .texture
                                .create_view(&wgpu::TextureViewDescriptor::default());
                            core.render(&view);
                            frame.present();
                        }
                        // Surface went stale (display change, sleep): reconfigure for the next frame.
                        Err(wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost) => {
                            surface.configure(&core.gpu.device, config)
                        }
                        Err(_) => {}
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = (position.x as f32, position.y as f32);
                if let Some(core) = &mut self.core {
                    core.cursor = Some((x, y));
                }
                if let Some(window) = &self.window {
                    let icon = if Self::in_resize_corner(window, x, y) {
                        CursorIcon::NwseResize
                    } else {
                        CursorIcon::Default
                    };
                    window.set_cursor(icon);

                    if let Some((sx, sy)) = self.left_down {
                        let threshold = 6.0 * window.scale_factor() as f32;
                        if (x - sx).hypot(y - sy) > threshold {
                            self.dragging = true;
                            self.left_down = None;
                            let _ = window.drag_window();
                        }
                    }
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(core) = &mut self.core {
                    core.cursor = None;
                }
                self.left_down = None;
                self.dragging = false;
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => {
                    if let (Some(core), Some(window)) = (&self.core, &self.window) {
                        #[cfg(target_os = "macos")]
                        if macos::is_covered_by_windows(window) {
                            macos::reveal_desktop();
                            self.left_down = None;
                            self.dragging = false;
                            return;
                        }
                        if let Some((x, y)) = core.cursor {
                            if Self::in_resize_corner(window, x, y) {
                                let _ = window.drag_resize_window(ResizeDirection::SouthEast);
                            } else {
                                self.left_down = Some((x, y));
                                self.dragging = false;
                            }
                        }
                    }
                }
                (MouseButton::Left, ElementState::Released) => {
                    if self.left_down.take().is_some() && !self.dragging {
                        if let Some(core) = &mut self.core {
                            if let Some((x, y)) = core.cursor {
                                core.click(x, y, false);
                            }
                        }
                    }
                    self.dragging = false;
                }
                (MouseButton::Right | MouseButton::Middle, ElementState::Pressed) => {
                    if let Some(core) = &mut self.core {
                        if let Some((x, y)) = core.cursor {
                            core.click(x, y, true);
                        }
                    }
                }
                _ => {}
            },
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state == ElementState::Pressed && !event.repeat => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    match code {
                        KeyCode::Escape | KeyCode::KeyQ => event_loop.exit(),
                        KeyCode::KeyH => {
                            if let Some(core) = &mut self.core {
                                core.hud.panel = !core.hud.panel;
                                let text = core.hud.t(if core.hud.panel {
                                    Msg::PanelOn
                                } else {
                                    Msg::PanelOff
                                });
                                core.hud.say(text.to_string());
                                self.mark_dirty();
                            }
                        }
                        KeyCode::KeyG => {
                            if let Some(core) = &mut self.core {
                                core.hud.table = !core.hud.table;
                                let text = core.hud.t(if core.hud.table {
                                    Msg::TableOn
                                } else {
                                    Msg::TableOff
                                });
                                core.hud.say(text.to_string());
                                self.mark_dirty();
                            }
                        }
                        KeyCode::KeyT => {
                            if let Some(core) = &mut self.core {
                                core.cycle_time();
                            }
                        }
                        KeyCode::KeyL => {
                            if let Some(core) = &mut self.core {
                                core.hud.cycle_labels();
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut wake = None;
        if let Some(t) = self.dirty_since {
            if now.duration_since(t) >= SAVE_DELAY {
                self.save();
            } else {
                wake = Some(t + SAVE_DELAY);
            }
        }
        if !self.occluded {
            if now >= self.next_frame {
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            wake = Some(wake.map_or(self.next_frame, |w| w.min(self.next_frame)));
        }
        event_loop.set_control_flow(match wake {
            Some(t) => ControlFlow::WaitUntil(t),
            None => ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if self.dirty_since.is_some() {
            self.save();
        }
    }
}

/// Single instance: a new start terminates any other running copy of this binary (same file name,
/// so `cargo run` and the .app bundle replace each other). SIGTERM is enough: UI state is saved
/// debounced, at most the last 1.5 s of moves are lost.
fn kill_previous() {
    let Some(name) = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name()?.to_str().map(String::from))
    else {
        return;
    };
    let me = std::process::id().to_string();
    let Ok(out) = std::process::Command::new("pgrep")
        .args(["-x", &name])
        .output()
    else {
        return;
    };
    for pid in String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .filter(|p| *p != me)
    {
        let _ = std::process::Command::new("kill").arg(pid).status();
    }
}

fn main() {
    kill_previous();
    let mut args = std::env::args().skip(1);
    let mut config_path = config::default_path();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" | "-c" => match args.next() {
                Some(p) => config_path = PathBuf::from(p),
                None => {
                    eprintln!("--config needs a path");
                    return;
                }
            },
            _ => {
                eprintln!("usage: widget [--config path.yaml]");
                return;
            }
        }
    }
    let mut config = WidgetConfig::load_or_create(&config_path);
    config.apply_saved(&config_path);
    // Env host is runtime-only: never written back into the YAML.
    let extra_host = std::env::var("PC_AQUARIUM_REMOTE")
        .ok()
        .as_deref()
        .and_then(RemoteConfig::from_spec)
        // A host already in the YAML keeps its YAML name; don't add it a second time under its IP.
        .filter(|e| !config.hosts.iter().any(|h| h.host.trim() == e.host));
    let frame_dur = Duration::from_secs_f64(1.0 / config.fps.clamp(5, 240) as f64);
    // Never faster than the active rate.
    let idle_dur =
        Duration::from_secs_f64(1.0 / config.idle_fps.clamp(1, config.fps.clamp(5, 240)) as f64);

    let event_loop = EventLoop::new().expect("event loop");
    let mut app = App {
        extra_host,
        config,
        config_path,
        dirty_since: None,
        frame_dur,
        idle_dur,
        last_input: Instant::now(),
        next_frame: Instant::now(),
        occluded: false,
        window: None,
        core: None,
        last: Instant::now(),
        surface: None,
        config_gpu: None,
        left_down: None,
        dragging: false,
    };
    event_loop.run_app(&mut app).expect("run");
}
