//! Uygulamanın çekirdeği: veri kaynağı, simülasyon, çizim ve bilgi katmanı bir arada.
//!
//! Pencereden bağımsızdır; ekran dışı çizimde (`--shot`) de aynen kullanılır.

use crate::flags::FlagAtlas;
use crate::gfx::fishdraw::FishInstance;
use crate::gfx::renderer::{BubbleInstance, Frame, Renderer};
use crate::gfx::ui::Painter;
use crate::gfx::{Globals, Gpu};
use crate::fish::species::SpeciesId;
use crate::hud::{self, Hud, Labels, ToastKind};
use crate::lang::{self, Msg};
use crate::scene::env::floor_height;
use crate::scene::{self, Camera, SURFACE_Y};
use crate::sim::World;
use crate::sys::demo::Demo;
use crate::sys::remote::{RemoteConfig, RemoteSampler};
use crate::sys::{self, procs, Category, Snapshot};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Options {
    pub demo: bool,
    /// Günün saatini sabitler (0..24); yoksa bilgisayarın saati kullanılır.
    pub hour: Option<f32>,
    /// Elle seçilmiş gün saati (0 sabah .. 3 gece).
    pub tod: Option<usize>,
    pub labels: Labels,
    pub panel: bool,
    pub help: bool,
    /// İç çizim ölçeği (0.3..1); yoksa ekran boyutuna göre seçilir.
    pub scale: Option<f32>,
    pub ui_scale: Option<f32>,
    pub seed: u64,
}

enum Source {
    Real { rx: Receiver<Snapshot>, stop: Arc<AtomicBool> },
    Demo { demo: Box<Demo>, acc: f32 },
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Source::Real { stop, .. } = self {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

fn real_source() -> Source {
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));

    // Remote Linux via SSH if PC_AQUARIUM_REMOTE=user@host[:port] is set
    if let Ok(spec) = std::env::var("PC_AQUARIUM_REMOTE") {
        let mut config = RemoteConfig::default();
        if let Some((user, rest)) = spec.split_once('@') {
            config.user = user.to_string();
            if let Some((host, port)) = rest.split_once(':') {
                config.host = host.to_string();
                config.port = port.parse().unwrap_or(22);
            } else {
                config.host = rest.to_string();
            }
        } else {
            config.host = spec;
        }
        if let Ok(key) = std::env::var("PC_AQUARIUM_SSH_KEY") {
            config.key_path = Some(key);
        }

        let stop_clone = stop.clone();
        std::thread::spawn(move || {
            let mut sampler = RemoteSampler::new(config);
            while !stop_clone.load(Ordering::Relaxed) {
                match sampler.sample() {
                    Ok(snap) => { let _ = tx.send(snap); }
                    Err(e) => { eprintln!("remote sample error: {e}"); }
                }
                std::thread::sleep(Duration::from_millis(1800));
            }
        });
    } else {
        procs::spawn(tx, stop.clone(), Duration::from_millis(1500), Box::new(|| {}));
    }

    Source::Real { rx, stop }
}

/// Gölgelendirici zamanı bu kadar saniyede bir başa döner (yaklaşık 9 saat). Bu aralıkta tek
/// duyarlıklı sayının adımı 4 ms'nin altında kalır; hareket pürüzsüz görünür.
const SHADER_TIME_WRAP: f64 = 32768.0;

/// Elle seçilebilen gün saatleri: (saat, adı).
const TIMES: [(f32, Msg); 4] = [(7.1, Msg::TimeMorning), (13.0, Msg::TimeNoon), (18.9, Msg::TimeSunset), (23.5, Msg::TimeNight)];

/// Çözünürlüğe göre başlangıç çizim ölçeği: çok büyük ekranlarda sahne biraz küçük çizilir.
pub fn default_scale(w: u32, h: u32) -> f32 {
    let pixels = (w as f32 * h as f32).max(1.0);
    (2_800_000.0 / pixels).sqrt().clamp(0.5, 1.0)
}

pub struct Core {
    pub gpu: Gpu,
    pub renderer: Renderer,
    pub painter: Painter,
    pub flags: FlagAtlas,
    pub world: World,
    pub hud: Hud,
    source: Source,
    /// Başlangıçtan beri geçen süre (sn). Çift duyarlıklı: tek duyarlıklı sayaç günler
    /// sonra kare süresinden iri adımlara düşer ve zaman takılırdı.
    pub time: f64,
    drift: f64,
    hour_fixed: Option<f32>,
    tod: Option<usize>,
    /// İmlecin pencere içindeki konumu (piksel).
    pub cursor: Option<(f32, f32)>,
    pub ui_scale: f32,
    pub wallpaper: bool,
    /// Yazıların yerleşeceği alan (pencere içi piksel: sol, üst, genişlik, yükseklik); `None` ise
    /// pencerenin tamamı. Birden çok ekrana yayılmış duvar kâğıdında ana ekrandır.
    pub hud_area: Option<(i32, i32, i32, i32)>,
    /// Dondurulmuşken zaman ilerlemez (duvar kâğıdı öz sınaması için).
    pub frozen: bool,
    pub render_scale: f32,
    lists: Vec<Vec<FishInstance>>,
    bubbles: Vec<BubbleInstance>,
    known: HashMap<String, String>,
    primed: bool,
    seed: u64,
}

impl Core {
    pub fn new(gpu: Gpu, out_format: wgpu::TextureFormat, w: u32, h: u32, opts: &Options) -> Core {
        sys::memory_mark("başlangıç", "start");
        let assets = crate::fish::build_assets();
        sys::memory_mark("balık modelleri ve dokuları üretildi", "fish models and textures generated");
        let scenery = scene::env::build(7);
        let flags = FlagAtlas::new();
        sys::memory_mark("sahne ve bayraklar üretildi", "scenery and flags generated");
        let mut renderer = Renderer::new(&gpu, out_format, w, h, &assets, &scenery, &flags.pixels);
        sys::memory_mark("çizici kuruldu", "renderer created");
        // Ekran kartına yüklenen üretim verisi (dokular, sahne geometrisi) artık gerekmez.
        let (obstacles, anemone) = (scenery.obstacles.clone(), scenery.anemone);
        drop(assets);
        drop(scenery);
        sys::memory_mark("üretim verisi bırakıldı", "generation data released");
        let render_scale = opts.scale.unwrap_or_else(|| default_scale(w, h));
        renderer.resize(&gpu, w, h, render_scale);
        let world = World::new(opts.seed, w.max(1) as f32 / h.max(1) as f32, obstacles, anemone);
        let mut hud = Hud::new();
        hud.labels = opts.labels;
        hud.panel = opts.panel;
        if !opts.help {
            hud.help = 0.0;
        }
        let source = if opts.demo { Source::Demo { demo: Box::new(Demo::new(opts.seed)), acc: 10.0 } } else { real_source() };
        sys::memory_mark("dünya ve veri kaynağı", "world and data source");
        let painter = Painter::new();
        sys::memory_mark("yazı tipleri", "fonts");
        Core {
            gpu,
            renderer,
            painter,
            flags,
            world,
            hud,
            source,
            time: 0.0,
            drift: 0.0,
            hour_fixed: opts.hour,
            tod: opts.tod.filter(|i| *i < TIMES.len()),
            cursor: None,
            ui_scale: opts.ui_scale.unwrap_or(1.0),
            wallpaper: false,
            hud_area: None,
            frozen: false,
            render_scale,
            lists: Vec::new(),
            bubbles: Vec::new(),
            known: HashMap::new(),
            primed: false,
            seed: opts.seed,
        }
    }

    pub fn is_demo(&self) -> bool {
        matches!(self.source, Source::Demo { .. })
    }

    /// Gerçek süreçler ile gösterim verisi arasında geçiş yapar.
    pub fn set_demo(&mut self, on: bool) {
        if on == self.is_demo() {
            return;
        }
        self.source = if on { Source::Demo { demo: Box::new(Demo::new(self.seed)), acc: 10.0 } } else { real_source() };
        // Balıkların hepsi değişeceği için tek tek bildirim gösterilmez.
        self.primed = false;
        let text = self.hud.t(if on { Msg::DemoData } else { Msg::RealProcesses });
        self.hud.say(text.to_string());
    }

    /// Dil değiştikten sonra çağrılır: metinler hemen, program adları ilk veriyle yenilenir.
    pub fn language_changed(&mut self) {
        self.hud.lang = lang::current();
        if let Source::Demo { acc, .. } = &mut self.source {
            // Demo verisi beklemeden yeni dilde üretilsin.
            *acc = 10.0;
        }
        // Adlar değiştiği için "girdi / gitti" bildirimi üretilmesin; eski dilde yazılmış
        // bildirimler de ekranda kalmasın.
        self.primed = false;
        self.hud.toasts.clear();
        // Bildirim yeni dilde yazılır; dilin adı kendi dilindedir.
        let now = lang::current();
        let msg = if lang::choice().is_some() { Msg::LanguageIs } else { Msg::LanguageFollowsWindows };
        self.hud.say(lang::fill(lang::in_lang(msg, now), &[now.native_name()]));
    }

    pub fn hour(&self) -> f32 {
        match self.tod {
            Some(i) => TIMES[i].0,
            None => self.hour_fixed.unwrap_or_else(sys::local_hour),
        }
    }

    pub fn tod(&self) -> Option<usize> {
        self.tod
    }

    /// Günün saatini sabitler (tanıtım görüntülerinde gün döngüsünü göstermek için); `None`
    /// bilgisayarın saatine döner.
    pub fn set_hour(&mut self, hour: Option<f32>) {
        self.hour_fixed = hour;
        self.tod = None;
    }

    fn tod_name(&self) -> &'static str {
        match self.tod {
            Some(i) => lang::text(TIMES[i].1),
            None => "",
        }
    }

    /// Günün saati: otomatik → sabah → öğle → gün batımı → gece → otomatik.
    pub fn cycle_time(&mut self) {
        self.tod = match self.tod {
            None => Some(0),
            Some(i) if i + 1 < TIMES.len() => Some(i + 1),
            Some(_) => None,
        };
        let text = match self.tod {
            Some(_) => self.tod_name().to_string(),
            None => self.hud.t(Msg::TimeSystemClock).to_string(),
        };
        self.hud.say(text);
    }

    pub fn out_size(&self) -> (u32, u32) {
        self.renderer.out_size()
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.renderer.resize(&self.gpu, w, h, self.render_scale);
        self.world.set_aspect(w.max(1) as f32 / h.max(1) as f32);
    }

    pub fn set_render_scale(&mut self, k: f32) {
        self.render_scale = k.clamp(0.3, 1.0);
        let (w, h) = self.out_size();
        self.renderer.resize(&self.gpu, w, h, self.render_scale);
    }

    fn camera(&self) -> Camera {
        let (w, h) = self.out_size();
        Camera::new(w as f32 / h as f32, self.time)
    }

    /// Anahtarı verilen programın balığının ekrandaki yeri (ör. "chrome").
    pub fn screen_pos_of(&self, key: &str) -> Option<(f32, f32)> {
        let (w, h) = self.out_size();
        let cam = self.camera();
        let f = self.world.fish.iter().find(|f| f.info.key.eq_ignore_ascii_case(key))?;
        cam.project(f.pos, w as f32, h as f32).map(|p| (p.0.x, p.0.y))
    }

    fn apply(&mut self, snap: Snapshot) {
        let mut now: HashMap<String, String> = HashMap::with_capacity(snap.entries.len());
        for e in &snap.entries {
            if e.category != Category::SystemHost {
                now.insert(e.key.clone(), e.title().to_string());
            }
        }
        if self.primed {
            let joined: Vec<&String> = now.iter().filter(|(k, _)| !self.known.contains_key(*k)).map(|(_, v)| v).collect();
            let left: Vec<&String> = self.known.iter().filter(|(k, _)| !now.contains_key(*k)).map(|(_, v)| v).collect();
            // Toplu değişimlerde (ör. veri kaynağı değişince) ekranı bildirimle doldurma.
            if joined.len() + left.len() <= 4 {
                for name in joined {
                    let text = lang::fill(self.hud.t(Msg::JoinedTank), &[name]);
                    self.hud.toast(text, ToastKind::Joined);
                }
                for name in left {
                    let text = lang::fill(self.hud.t(Msg::SwamAway), &[name]);
                    self.hud.toast(text, ToastKind::Left);
                }
            }
        }
        let primed = self.primed;
        self.known = now;
        self.primed = true;
        self.world.apply_snapshot(snap);
        // Çalışırken büyüyüp balinaya dönüşen program bildirilir (veri kaynağı değişirken değil).
        for (key, species) in std::mem::take(&mut self.world.evolved) {
            if let (true, SpeciesId::Whale, Some(name)) = (primed, species, self.known.get(&key)) {
                let text = lang::fill(self.hud.t(Msg::BecameWhale), &[name]);
                self.hud.toast(text, ToastKind::Grew);
            }
        }
    }

    /// Tanılama: örnek verideki bir programın belleğini (MB) değiştirir. Örnek veride değilse ya
    /// da program yoksa `false`.
    pub fn demo_memory(&mut self, key: &str, mem_mb: f32) -> bool {
        match &mut self.source {
            Source::Demo { demo, .. } => demo.set_memory(key, mem_mb),
            _ => false,
        }
    }

    fn poll_source(&mut self, dt: f32) -> Option<Snapshot> {
        match &mut self.source {
            Source::Real { rx, .. } => {
                let mut last = None;
                while let Ok(s) = rx.try_recv() {
                    last = Some(s);
                }
                last
            }
            Source::Demo { demo, acc } => {
                *acc += dt;
                if *acc >= 1.5 {
                    *acc = 0.0;
                    Some(demo.step(1.5))
                } else {
                    None
                }
            }
        }
    }

    /// Simülasyonu `dt` saniye ilerletir.
    pub fn tick(&mut self, dt: f32) {
        if self.frozen {
            return;
        }
        let dt = dt.clamp(0.0, 0.1);
        self.time += dt as f64;
        self.drift += dt as f64 * (0.0035 + 0.012 * self.world.current() as f64);
        if let Some(snap) = self.poll_source(dt) {
            self.apply(snap);
        }
        let (w, h) = self.out_size();
        let cam = self.camera();
        // Panelin üstündeyken arkasındaki balık seçilmez; imleç bir bayrağın üstündeyse o
        // ülkeye bağlı balıklar vurgulanır.
        let over_panel = self.hud.over_panel(self.cursor);
        self.world.hovered = if over_panel { None } else { self.cursor.and_then(|c| self.world.pick(&cam, c.0, c.1, w as f32, h as f32)) };
        self.world.highlight = match self.hud.flag_hover {
            Some(hud::FlagHover::Country(code)) if over_panel => Some(code),
            _ => None,
        };
        let flags = &mut self.flags;
        self.world.update(dt, &mut |code| flags.cell(code) as i32);
        self.hud.update(dt);
    }

    /// Yazı alanı [sol, üst, sağ, alt]: seçilen alan pencerenin içindeyse o, değilse pencerenin tamamı.
    fn hud_rect(&self, w: u32, h: u32) -> [f32; 4] {
        match self.hud_area {
            Some((x, y, aw, ah)) if aw >= 320 && ah >= 240 && x >= 0 && y >= 0 && x + aw <= w as i32 && y + ah <= h as i32 => [x as f32, y as f32, (x + aw) as f32, (y + ah) as f32],
            _ => [0.0, 0.0, w as f32, h as f32],
        }
    }

    /// Ekran görüntüsü için: ilk veriyi bekler, sonra balıklar yerleşsin diye zamanı ileri sarar.
    pub fn warm_up(&mut self, seconds: f32) {
        if let Source::Real { rx, .. } = &self.source {
            if let Ok(snap) = rx.recv_timeout(Duration::from_secs(6)) {
                self.apply(snap);
            }
        } else if let Source::Demo { acc, .. } = &mut self.source {
            *acc = 10.0;
        }
        let steps = (seconds * 30.0) as u32;
        for _ in 0..steps {
            self.tick(1.0 / 30.0);
        }
    }

    fn build(&mut self) -> Globals {
        let (ow, oh) = self.out_size();
        let (iw, ih) = self.renderer.size();
        let cam = self.camera();
        let hour = self.hour();
        let look = scene::look_for(hour, self.world.turbidity());
        // Gölgelendiriciler tek duyarlıklı çalışır; zaman, duyarlığın yettiği bir aralıkta sarılır.
        let shader_time = (self.time % SHADER_TIME_WRAP) as f32;
        let globals = scene::globals(&cam, &look, shader_time, self.world.current(), (self.drift % 4096.0) as f32, iw, ih);
        self.lists = self.world.fish_instances();
        self.bubbles = self.world.bubble_instances();
        self.painter.begin();
        let view = hud::View {
            world: &self.world,
            cam: &cam,
            w: ow as f32,
            h: oh as f32,
            area: self.hud_rect(ow, oh),
            scale: self.ui_scale,
            cursor: self.cursor,
            hour,
            tod: self.tod_name(),
            demo: matches!(self.source, Source::Demo { .. }),
            wallpaper: self.wallpaper,
        };
        self.hud.draw(&mut self.painter, &mut self.flags, &view);
        for (cell, px) in self.flags.pending.drain(..) {
            self.renderer.write_flag_cell(&self.gpu, cell, &px);
        }
        globals
    }

    pub fn render(&mut self, view: &wgpu::TextureView) {
        let globals = self.build();
        let frame = Frame { globals, fish: &self.lists, bubbles: &self.bubbles };
        self.renderer.render(&self.gpu, &frame, Some(&mut self.painter), view);
    }

    /// Geçerli kareyi ekran dışında çizip RGBA piksel olarak verir.
    pub fn shot(&mut self) -> (u32, u32, Vec<u8>) {
        let globals = self.build();
        let frame = Frame { globals, fish: &self.lists, bubbles: &self.bubbles };
        let img = self.renderer.render_to_image(&self.gpu, &frame, Some(&mut self.painter));
        let (w, h) = self.renderer.out_size();
        (w, h, img)
    }

    /// Sol tık yem atar, sağ tık yakındaki balıkları ürkütür.
    pub fn click(&mut self, x: f32, y: f32, right: bool) {
        // Panele yapılan tıklama akvaryuma geçmez.
        if self.hud.over_panel(Some((x, y))) {
            return;
        }
        let (w, h) = self.out_size();
        let cam = self.camera();
        let (ro, rd) = cam.ray(x, y, w as f32, h as f32);
        if rd.z.abs() < 1e-4 {
            return;
        }
        let hit = |zp: f32| ro + rd * ((zp - ro.z) / rd.z);
        if right {
            self.world.startle(hit(-1.0), 4.0);
            return;
        }
        let mut p = hit(-1.5);
        p.y = p.y.min(SURFACE_Y - 0.4).max(floor_height(p.x, p.z) + 0.6);
        self.world.feed(p);
    }
}
