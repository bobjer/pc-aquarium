//! Minimal stubs so the Windows-heavy code can still compile on macOS / Linux.

pub mod screens {
    use crate::lang::Lang;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Choice {
        One(usize),
        All,
    }

    impl Default for Choice {
        fn default() -> Self { Choice::One(1) }
    }

    impl Choice {
        pub fn to_text(self) -> String {
            match self {
                Choice::One(n) => n.to_string(),
                Choice::All => "all".into(),
            }
        }
        pub fn parse(s: &str) -> Option<Self> {
            if s == "all" { Some(Choice::All) } else { s.parse().ok().map(Choice::One) }
        }
        pub fn next(self, _count: usize) -> Self { self }
    }

    pub struct DummyScreen { pub x: i32, pub y: i32 }
    impl DummyScreen {
        pub fn rect(&self) -> (i32, i32, i32, i32) { (0, 0, 0, 0) }
    }

    pub struct DummyLayout { pub rect: (i32, i32, i32, i32), pub hud: (i32, i32, i32, i32) }

    pub fn list() -> Vec<DummyScreen> { Vec::new() }
    pub fn describe(_s: &[DummyScreen], _i: usize, _lang: Lang) -> String { String::new() }
    pub fn layout(_s: &[DummyScreen], _c: Choice) -> Option<DummyLayout> { None }
    pub fn choice_name(_s: &[DummyScreen], _c: Choice, _lang: Lang) -> String { String::new() }
}

pub mod wallpaper {
    pub enum Strategy { WorkerW, Progman }
    pub fn covered_screens(_hwnd: *mut std::ffi::c_void, _rects: &[(i32, i32, i32, i32)]) -> Vec<bool> { Vec::new() }
    pub fn probe_mean(_rect: (i32, i32, i32, i32)) -> [u8; 3] { [0, 0, 0] }
}

pub mod vsync {
    pub struct Ticker;
    impl Ticker {
        pub fn spawn<F: Fn() + Send + 'static>(_f: F) -> Self { Ticker }
        pub fn hz(&self) -> Option<f32> { None }
    }
    pub fn divisor(_hz: f32, _want: f32) -> Option<u32> { None }
    pub fn timing() -> Option<(u64, u64)> { None }
    pub fn qpc() -> u64 { 0 }
    pub fn qpc_frequency() -> u64 { 1 }
}

pub mod tray {
    pub struct Tray;
    pub enum TrayCmd {}
    pub const F_AUTOSTART: u32 = 0;
    pub const F_DEMO: u32 = 0;
    pub const F_LANG_SHIFT: u32 = 0;
    pub const F_PANEL: u32 = 0;
    pub const F_SCREEN_SHIFT: u32 = 0;
    pub const F_WALLPAPER: u32 = 0;
}
