//! Uygulamanın çekirdeği: veri kaynağı, simülasyon, çizim ve bilgi katmanı bir arada.
//!
//! Pencereden bağımsızdır; ekran dışı çizimde (`--shot`) de aynen kullanılır.

use crate::fish::species::SpeciesId;
use crate::flags::FlagAtlas;
use crate::gfx::fishdraw::FishInstance;
use crate::gfx::renderer::{BubbleInstance, Frame, Renderer};
use crate::gfx::ui::Painter;
use crate::gfx::{Globals, Gpu};
use crate::hud::{self, Hud, Labels, ToastKind};
use crate::lang::{self, Msg};
use crate::scene::env::{floor_height, Rock};
use crate::scene::{self, Camera, SURFACE_Y};
use crate::sim::World;
use crate::sys::demo::Demo;
use crate::sys::disk::{self, DiskHandle, DiskResult};
use crate::sys::remote::{RemoteConfig, RemoteSampler};
use crate::sys::{self, procs, Category, HostStat, HostStatus, ProcEntry, Snapshot};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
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
    pub sources: Sources,
}

enum Source {
    Real {
        rx: Receiver<Snapshot>,
        stop: Arc<AtomicBool>,
    },
    Demo {
        demo: Box<Demo>,
        acc: f32,
    },
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Source::Real { stop, .. } = self {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

/// Where the real data comes from: this machine plus any number of SSH hosts.
#[derive(Clone, Debug)]
pub struct Sources {
    pub local_name: String,
    /// Seconds between samples.
    pub poll_secs: f32,
    /// Remote: full process listing every N-th sample.
    pub ps_every: u32,
    pub hosts: Vec<RemoteConfig>,
}

impl Default for Sources {
    fn default() -> Self {
        Sources {
            local_name: "local".into(),
            poll_secs: 1.5,
            ps_every: 5,
            hosts: Vec::new(),
        }
    }
}

/// Latest result of one remote host, written by its thread and read by the aggregator.
struct RemoteSlot {
    stat: HostStat,
    entries: Vec<ProcEntry>,
    procs: u32,
    conns: u32,
}

/// Samples a missing process stays announced as having left.
const LEAVE_GRACE: u8 = 3;
/// Samples a local process stays in the tank after it stopped looking like a service.
const HOLD_SAMPLES: u32 = 8;

/// Hysteresis for the local machine's fish when remotes own the tank: an entry that is (or
/// was recently) a service / high-resource process is kept for `HOLD_SAMPLES` more samples,
/// so CPU or connection counts crossing a threshold do not make the fish pop in and out.
#[derive(Default)]
struct Sticky {
    held: HashMap<String, (ProcEntry, u32)>,
}

impl Sticky {
    fn filter(&mut self, entries: Vec<ProcEntry>) -> Vec<ProcEntry> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        // `cpu` is a share of the whole machine; top-style % (100 = one core) = cpu * cores.
        let cores = std::thread::available_parallelism().map_or(1.0, |n| n.get() as f32);
        for e in entries {
            seen.insert(e.key.clone());
            if e.is_service()
                || e.is_high_resource()
                || e.category == Category::Dev
                || e.cpu * cores >= 80.0
            {
                self.held.insert(e.key.clone(), (e.clone(), 0));
                out.push(e);
            } else if let Some((_, age)) = self.held.get_mut(&e.key) {
                *age += 1;
                if *age <= HOLD_SAMPLES {
                    out.push(e);
                }
            }
        }
        // Vanished from the listing (e.g. dropped by its size cut): show the last copy a while.
        for (k, (old, age)) in self.held.iter_mut() {
            if !seen.contains(k) {
                *age += 1;
                if *age <= HOLD_SAMPLES {
                    out.push(old.clone());
                }
            }
        }
        self.held.retain(|_, (_, age)| *age <= HOLD_SAMPLES);
        out
    }
}

/// Sleeps `d` in short steps so a stop request is noticed quickly.
fn nap(stop: &AtomicBool, d: Duration) {
    let mut left = d;
    while left > Duration::ZERO && !stop.load(Ordering::Relaxed) {
        let step = left.min(Duration::from_millis(100));
        std::thread::sleep(step);
        left -= step;
    }
}

fn host_thread(
    i: usize,
    cfg: RemoteConfig,
    slots: Arc<Mutex<Vec<RemoteSlot>>>,
    stop: Arc<AtomicBool>,
    poll: Duration,
    ps_every: u32,
    max_fish: usize,
) {
    let spawned = std::thread::Builder::new()
        .name(format!("ssh-{}", cfg.name))
        .spawn(move || {
            let mut sampler = RemoteSampler::new(cfg.clone(), poll, ps_every);
            let mut last_err = String::new();
            while !stop.load(Ordering::Relaxed) {
                let res = sampler.sample();
                // The stream itself paces the samples: no extra wait after a good one.
                let mut wait = Duration::ZERO;
                {
                    let mut all = slots.lock().unwrap_or_else(|e| e.into_inner());
                    let slot = &mut all[i];
                    match res {
                        Ok(mut snap) => {
                            last_err.clear();
                            snap.entries.truncate(max_fish);
                            for e in &mut snap.entries {
                                e.detail = format!("{} ({})", e.title(), cfg.name);
                                e.key = format!("{}:{}", cfg.name, e.key);
                            }
                            slot.stat = HostStat {
                                name: cfg.name.clone(),
                                status: HostStatus::Online,
                                cpu: snap.cpu_total,
                                mem_used_gb: snap.mem_used_gb,
                                mem_total_gb: snap.mem_total_gb,
                                load: snap.load,
                                ncpu: snap.ncpu,
                            };
                            slot.entries = snap.entries;
                            slot.procs = snap.proc_count;
                            slot.conns = snap.conn_count;
                        }
                        Err(e) => {
                            if e != last_err {
                                eprintln!("{}: {e}", cfg.name);
                                last_err = e;
                            }
                            slot.stat.status = HostStatus::Offline;
                            slot.entries.clear();
                            slot.procs = 0;
                            slot.conns = 0;
                            wait = poll.max(Duration::from_secs(5)); // do not hammer a dead host
                        }
                    }
                }
                nap(&stop, wait);
            }
        });
    if let Err(e) = spawned {
        eprintln!("cannot start ssh thread: {e}");
    }
}

fn real_source(src: &Sources) -> Source {
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let poll = Duration::from_secs_f32(src.poll_secs.max(0.5));
    let slots: Vec<RemoteSlot> = src
        .hosts
        .iter()
        .map(|h| RemoteSlot {
            stat: HostStat {
                name: h.name.clone(),
                status: HostStatus::Connecting,
                cpu: 0.0,
                mem_used_gb: 0.0,
                mem_total_gb: 0.0,
                load: None,
                ncpu: 0,
            },
            entries: Vec::new(),
            procs: 0,
            conns: 0,
        })
        .collect();
    let slots = Arc::new(Mutex::new(slots));
    let max_fish = (60 / src.hosts.len().max(1)).clamp(15, 60);
    for (i, cfg) in src.hosts.iter().enumerate() {
        host_thread(
            i,
            cfg.clone(),
            slots.clone(),
            stop.clone(),
            poll,
            src.ps_every,
            max_fish,
        );
    }

    let (stop_c, local_name, has_remotes) =
        (stop.clone(), src.local_name.clone(), !src.hosts.is_empty());
    std::thread::Builder::new()
        .name("sampler".into())
        .spawn(move || {
            let mut local = procs::Sampler::new();
            let mut sticky = Sticky::default();
            // CPU use is a delta between two samples: the first one reads zero.
            local.sample();
            nap(&stop_c, Duration::from_millis(450));
            while !stop_c.load(Ordering::Relaxed) {
                let mut snap = local.sample();
                if has_remotes {
                    // Remote machines own the tank; from this one only services stay.
                    snap.entries = sticky.filter(std::mem::take(&mut snap.entries));
                    for e in &mut snap.entries {
                        e.detail = format!("{} ({})", e.title(), local_name);
                        e.key = format!("{local_name}:{}", e.key);
                        e.school = false;
                    }
                }
                let mut hosts = vec![HostStat {
                    name: local_name.clone(),
                    status: HostStatus::Online,
                    cpu: snap.cpu_total,
                    mem_used_gb: snap.mem_used_gb,
                    mem_total_gb: snap.mem_total_gb,
                    load: snap.load,
                    ncpu: snap.ncpu,
                }];
                {
                    let all = slots.lock().unwrap_or_else(|e| e.into_inner());
                    for slot in all.iter() {
                        hosts.push(slot.stat.clone());
                        snap.entries.extend(slot.entries.iter().cloned());
                        snap.proc_count += slot.procs;
                        snap.conn_count += slot.conns;
                    }
                }
                snap.entries.retain(|e| !e.is_system());
                snap.hosts = hosts;
                if tx.send(snap).is_err() {
                    break;
                }
                nap(&stop_c, poll);
            }
        })
        .expect("cannot start sampler thread");

    Source::Real { rx, stop }
}

/// Gölgelendirici zamanı bu kadar saniyede bir başa döner (yaklaşık 9 saat). Bu aralıkta tek
/// duyarlıklı sayının adımı 4 ms'nin altında kalır; hareket pürüzsüz görünür.
const SHADER_TIME_WRAP: f64 = 32768.0;

/// Elle seçilebilen gün saatleri: (saat, adı).
const TIMES: [(f32, Msg); 4] = [
    (7.1, Msg::TimeMorning),
    (13.0, Msg::TimeNoon),
    (18.9, Msg::TimeSunset),
    (23.5, Msg::TimeNight),
];

/// Çözünürlüğe göre başlangıç çizim ölçeği: çok büyük ekranlarda sahne biraz küçük çizilir.
pub fn default_scale(w: u32, h: u32) -> f32 {
    let pixels = (w as f32 * h as f32).max(1.0);
    (2_800_000.0 / pixels).sqrt().clamp(0.5, 1.0)
}

/// A seabed rock standing for a big file/folder of the disk.
struct RockSlot {
    rock: Rock,
    item: Option<RockItem>,
}

struct RockItem {
    path: std::path::PathBuf,
    /// "~/Movies — 42.3 GB"
    title: String,
    /// "+3.2 GB / 24h" when growing.
    growth: Option<String>,
    /// Bubbles per second (0 = not growing).
    rate: f32,
    acc: f32,
}

/// Index of the assigned rock under pixel (px, py) of a w x h output (same space as the cursor).
/// The ellipse is the rock's projected half extents, with a few pixels of slack for tiny rocks.
fn pick_rock_in(
    rocks: &[RockSlot],
    cam: &Camera,
    px: f32,
    py: f32,
    w: f32,
    h: f32,
) -> Option<usize> {
    let mut best: Option<(f32, usize)> = None;
    for (i, slot) in rocks.iter().enumerate() {
        if slot.item.is_none() {
            continue;
        }
        let Some((c, depth)) = cam.project(slot.rock.pos, w, h) else {
            continue;
        };
        let ppu = h / (2.0 * depth * (cam.fov_y * 0.5).tan());
        let (rx, ry) = (
            (slot.rock.half.x * ppu).max(10.0),
            (slot.rock.half.y * ppu).max(10.0),
        );
        let (dx, dy) = ((px - c.x) / rx, (py - c.y) / ry);
        if dx * dx + dy * dy <= 1.0 && best.is_none_or(|b| depth < b.0) {
            best = Some((depth, i));
        }
    }
    best.map(|b| b.1)
}

/// Hover starts only when the pointer moved. A still cursor, a stats refresh, or a fish
/// swimming underneath must not open a new pill; the current target stays only while it
/// is still under the pointer.
fn hold_or_pick<T: Copy + PartialEq>(
    current: Option<T>,
    picked: Option<T>,
    pointer_moved: bool,
) -> Option<T> {
    if pointer_moved {
        picked
    } else if current.is_some() && current == picked {
        current
    } else {
        None
    }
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
    /// İmlecin pencere içindeki konumu (piksel). Yalnızca gerçek işaretçi olaylarından gelir.
    pub cursor: Option<(f32, f32)>,
    /// Last cursor used to decide hover, so a still pointer does not re-hit a new fish.
    hover_probe: Option<(f32, f32)>,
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
    /// Consecutive snapshots a `known` key has been missing (leave notices wait for a few).
    absent: HashMap<String, u8>,
    primed: bool,
    seed: u64,
    sources: Sources,
    disk: Option<DiskHandle>,
    disk_seen: u64,
    /// The 13 rocks, biggest first.
    rocks: Vec<RockSlot>,
    rock_hover: Option<usize>,
    /// Last growth notice per path (unix seconds): one per item per 24 h.
    notified: HashMap<String, u64>,
    notices: Vec<String>,
    disk_history: Option<BTreeMap<String, Vec<(u64, u64)>>>,
}

impl Core {
    pub fn new(gpu: Gpu, out_format: wgpu::TextureFormat, w: u32, h: u32, opts: &Options) -> Core {
        sys::memory_mark("başlangıç", "start");
        let assets = crate::fish::build_assets();
        sys::memory_mark(
            "balık modelleri ve dokuları üretildi",
            "fish models and textures generated",
        );
        let scenery = scene::env::build(7);
        let flags = FlagAtlas::new();
        sys::memory_mark("sahne ve bayraklar üretildi", "scenery and flags generated");
        let mut renderer = Renderer::new(&gpu, out_format, w, h, &assets, &scenery, &flags.pixels);
        sys::memory_mark("çizici kuruldu", "renderer created");
        // Ekran kartına yüklenen üretim verisi (dokular, sahne geometrisi) artık gerekmez.
        let (obstacles, anemone) = (scenery.obstacles.clone(), scenery.anemone);
        let mut rocks = scenery.rocks.clone();
        rocks.sort_by(|a, b| b.r.total_cmp(&a.r));
        let rocks = rocks
            .into_iter()
            .map(|rock| RockSlot { rock, item: None })
            .collect();
        drop(assets);
        drop(scenery);
        sys::memory_mark("üretim verisi bırakıldı", "generation data released");
        let render_scale = opts.scale.unwrap_or_else(|| default_scale(w, h));
        renderer.resize(&gpu, w, h, render_scale);
        let world = World::new(
            opts.seed,
            w.max(1) as f32 / h.max(1) as f32,
            obstacles,
            anemone,
        );
        let mut hud = Hud::new();
        hud.labels = opts.labels;
        hud.panel = opts.panel;
        if !opts.help {
            hud.help = 0.0;
        }
        let source = if opts.demo {
            Source::Demo {
                demo: Box::new(Demo::new(opts.seed)),
                acc: 10.0,
            }
        } else {
            real_source(&opts.sources)
        };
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
            hover_probe: None,
            ui_scale: opts.ui_scale.unwrap_or(1.0),
            wallpaper: false,
            hud_area: None,
            frozen: false,
            render_scale,
            lists: Vec::new(),
            bubbles: Vec::new(),
            known: HashMap::new(),
            absent: HashMap::new(),
            primed: false,
            seed: opts.seed,
            sources: opts.sources.clone(),
            disk: None,
            disk_seen: 0,
            rocks,
            rock_hover: None,
            notified: HashMap::new(),
            notices: Vec::new(),
            disk_history: None,
        }
    }

    /// Starts the background disk scanner (the biggest files/folders become the seabed rocks).
    pub fn start_disk(&mut self, cfg: &crate::sys::config::DiskCfg) {
        if cfg.enabled && self.disk.is_none() {
            // Rocks right away from the saved history; the first real scan takes many minutes.
            let items = disk::items_from_history(&cfg.history);
            if !items.is_empty() {
                self.apply_items(&items);
            }
            self.disk = Some(disk::start(cfg));
        }
    }

    /// New size history after a scan, for the config file (`None` when nothing changed).
    pub fn take_disk_history(&mut self) -> Option<BTreeMap<String, Vec<(u64, u64)>>> {
        self.disk_history.take()
    }

    fn apply_disk(&mut self, res: DiskResult) {
        self.apply_items(&res.items);
        self.disk_history = Some(res.history);
    }

    fn apply_items(&mut self, items: &[disk::DiskItem]) {
        let now = disk::unix_now();
        eprintln!(
            "disk: {} items, {} rocks assigned",
            items.len(),
            items.len().min(self.rocks.len())
        );
        for (i, slot) in self.rocks.iter_mut().enumerate() {
            slot.item = items.get(i).map(|it| {
                let growth = it
                    .growth
                    .map(|g| format!("+{} / {}", disk::fmt_bytes(g.delta), disk::fmt_span(g.secs)));
                if let Some(text) = &growth {
                    let key = it.path.to_string_lossy().into_owned();
                    if self
                        .notified
                        .get(&key)
                        .is_none_or(|t| now.saturating_sub(*t) >= 86_400)
                    {
                        self.notified.insert(key, now);
                        self.notices
                            .push(format!("{} {}", disk::display_path(&it.path), text));
                    }
                }
                RockItem {
                    path: it.path.clone(),
                    title: format!(
                        "{} \u{2014} {}",
                        disk::display_path(&it.path),
                        disk::fmt_bytes(it.bytes)
                    ),
                    growth,
                    rate: it.growth.map_or(0.0, |g| disk::bubble_rate(&g)),
                    acc: 0.0,
                }
            });
        }
        self.rock_hover = None;
    }

    fn poll_disk(&mut self, dt: f32) {
        if let Some(h) = &self.disk {
            let v = h.shared.version.load(Ordering::Acquire);
            if v != self.disk_seen {
                self.disk_seen = v;
                let res = h
                    .shared
                    .data
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                self.apply_disk(res);
            }
        }
        if !self.notices.is_empty() && self.hud.notice.is_none() {
            let text = self.notices.remove(0);
            self.hud.say(text);
        }
        for slot in &mut self.rocks {
            let Some(it) = &mut slot.item else { continue };
            if it.rate <= 0.0 {
                continue;
            }
            it.acc += it.rate * dt;
            while it.acc >= 1.0 {
                it.acc -= 1.0;
                let top = slot.rock.pos + glam::Vec3::Y * slot.rock.half.y;
                self.world.rock_bubble(top, slot.rock.half.x * 0.3);
            }
        }
    }

    /// Assigned rock under the pointer (nearest to the camera when they overlap).
    fn pick_rock(&self, cam: &Camera, px: f32, py: f32, w: f32, h: f32) -> Option<usize> {
        pick_rock_in(&self.rocks, cam, px, py, w, h)
    }

    pub fn is_demo(&self) -> bool {
        matches!(self.source, Source::Demo { .. })
    }

    /// Gerçek süreçler ile gösterim verisi arasında geçiş yapar.
    pub fn set_demo(&mut self, on: bool) {
        if on == self.is_demo() {
            return;
        }
        self.source = if on {
            Source::Demo {
                demo: Box::new(Demo::new(self.seed)),
                acc: 10.0,
            }
        } else {
            real_source(&self.sources)
        };
        // Balıkların hepsi değişeceği için tek tek bildirim gösterilmez.
        self.primed = false;
        let text = self.hud.t(if on {
            Msg::DemoData
        } else {
            Msg::RealProcesses
        });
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
        let msg = if lang::choice().is_some() {
            Msg::LanguageIs
        } else {
            Msg::LanguageFollowsWindows
        };
        self.hud
            .say(lang::fill(lang::in_lang(msg, now), &[now.native_name()]));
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
        let f = self
            .world
            .fish
            .iter()
            .find(|f| f.info.key.eq_ignore_ascii_case(key))?;
        cam.project(f.pos, w as f32, h as f32)
            .map(|p| (p.0.x, p.0.y))
    }

    fn apply(&mut self, snap: Snapshot) {
        let mut now: HashMap<String, String> = HashMap::with_capacity(snap.entries.len());
        for e in &snap.entries {
            if e.category != Category::SystemHost {
                now.insert(e.key.clone(), e.title().to_string());
            }
        }
        // `known` is what the user has been told is in the tank. A key joins at once but only
        // leaves after LEAVE_GRACE snapshots without it, so a process hovering at a threshold
        // does not produce "joined / swam away" pairs.
        let mut joined: Vec<String> = Vec::new();
        let mut left: Vec<String> = Vec::new();
        for (k, name) in &now {
            self.absent.remove(k);
            if !self.known.contains_key(k) {
                joined.push(name.clone());
                self.known.insert(k.clone(), name.clone());
            }
        }
        let gone: Vec<String> = self
            .known
            .keys()
            .filter(|k| !now.contains_key(*k))
            .cloned()
            .collect();
        for k in gone {
            let n = self.absent.entry(k.clone()).or_default();
            *n += 1;
            if *n >= LEAVE_GRACE {
                self.absent.remove(&k);
                left.extend(self.known.remove(&k));
            }
        }
        if self.primed && joined.len() + left.len() <= 4 {
            // Toplu değişimlerde (ör. veri kaynağı değişince) ekranı bildirimle doldurma.
            for name in joined {
                let text = lang::fill(self.hud.t(Msg::JoinedTank), &[&name]);
                self.hud.toast(text, ToastKind::Joined);
            }
            for name in left {
                let text = lang::fill(self.hud.t(Msg::SwamAway), &[&name]);
                self.hud.toast(text, ToastKind::Left);
            }
        }
        let primed = self.primed;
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
        // New hover only on a real pointer move (mouseenter). Snapshot refresh, a fish
        // swimming under a still cursor, or a layout rebuild must not open a pill.
        let pointer_moved = self.cursor != self.hover_probe;
        self.hover_probe = self.cursor;
        let over_panel = self.hud.over_panel(self.cursor);
        let picked = if over_panel {
            None
        } else {
            self.cursor
                .and_then(|c| self.world.pick(&cam, c.0, c.1, w as f32, h as f32))
        };
        self.world.hovered = hold_or_pick(self.world.hovered, picked, pointer_moved);
        self.world.highlight = match self.hud.flag_hover {
            Some(hud::FlagHover::Country(code)) if over_panel => Some(code),
            _ => None,
        };
        let rock = if over_panel || self.world.hovered.is_some() {
            None
        } else {
            self.cursor
                .and_then(|c| self.pick_rock(&cam, c.0, c.1, w as f32, h as f32))
        };
        self.rock_hover = hold_or_pick(self.rock_hover, rock, pointer_moved);
        self.poll_disk(dt);
        let flags = &mut self.flags;
        self.world.update(dt, &mut |code| flags.cell(code) as i32);
        self.hud.update(dt);
    }

    /// Yazı alanı [sol, üst, sağ, alt]: seçilen alan pencerenin içindeyse o, değilse pencerenin tamamı.
    fn hud_rect(&self, w: u32, h: u32) -> [f32; 4] {
        match self.hud_area {
            Some((x, y, aw, ah))
                if aw >= 320
                    && ah >= 240
                    && x >= 0
                    && y >= 0
                    && x + aw <= w as i32
                    && y + ah <= h as i32 =>
            {
                [x as f32, y as f32, (x + aw) as f32, (y + ah) as f32]
            }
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
        let globals = scene::globals(
            &cam,
            &look,
            shader_time,
            self.world.current(),
            (self.drift % 4096.0) as f32,
            iw,
            ih,
        );
        self.world.fish_instances(&mut self.lists);
        self.world.bubble_instances(&mut self.bubbles);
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
            rock_tip: self
                .rock_hover
                .and_then(|i| self.rocks[i].item.as_ref())
                .map(|it| (it.title.as_str(), it.growth.as_deref())),
        };
        self.hud.draw(&mut self.painter, &mut self.flags, &view);
        for (cell, px) in self.flags.pending.drain(..) {
            self.renderer.write_flag_cell(&self.gpu, cell, &px);
        }
        globals
    }

    pub fn render(&mut self, view: &wgpu::TextureView) {
        let globals = self.build();
        let frame = Frame {
            globals,
            fish: &self.lists,
            bubbles: &self.bubbles,
        };
        self.renderer
            .render(&self.gpu, &frame, Some(&mut self.painter), view);
    }

    /// Geçerli kareyi ekran dışında çizip RGBA piksel olarak verir.
    pub fn shot(&mut self) -> (u32, u32, Vec<u8>) {
        let globals = self.build();
        let frame = Frame {
            globals,
            fish: &self.lists,
            bubbles: &self.bubbles,
        };
        let img = self
            .renderer
            .render_to_image(&self.gpu, &frame, Some(&mut self.painter));
        let (w, h) = self.renderer.out_size();
        (w, h, img)
    }

    /// Sol tık yem atar, sağ tık yakındaki balıkları ürkütür.
    pub fn click(&mut self, x: f32, y: f32, right: bool) {
        // Panele yapılan tıklama akvaryuma geçmez.
        if self.hud.over_panel(Some((x, y))) {
            return;
        }
        if !right {
            if let Some(it) = self.rock_hover.and_then(|i| self.rocks[i].item.as_ref()) {
                reveal_in_finder(&it.path);
                return;
            }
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

/// `open -R <path>`: shows the item in Finder (macOS only).
fn reveal_in_finder(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    {
        let path = path.to_path_buf();
        // Wait in a throwaway thread so the child does not linger as a zombie.
        std::thread::spawn(move || {
            let _ = std::process::Command::new("open")
                .arg("-R")
                .arg(path)
                .status();
        });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
}

#[cfg(test)]
mod rock_tests {
    use super::*;

    #[test]
    fn cursor_at_rock_center_picks_that_rock() {
        let cam = Camera::new(16.0 / 9.0, 0.0);
        let (w, h) = (1040.0, 640.0);
        let item = || {
            Some(RockItem {
                path: "/x".into(),
                title: String::new(),
                growth: None,
                rate: 0.0,
                acc: 0.0,
            })
        };
        let mk = |x: f32, z: f32| RockSlot {
            rock: Rock {
                pos: glam::Vec3::new(x, -3.0, z),
                r: 1.0,
                half: glam::Vec2::new(1.0, 0.7),
            },
            item: item(),
        };
        let rocks = vec![mk(-4.0, 0.0), mk(3.0, -6.0), mk(0.0, 4.0)];
        for (i, r) in rocks.iter().enumerate() {
            let (c, _) = cam.project(r.rock.pos, w, h).unwrap();
            assert_eq!(pick_rock_in(&rocks, &cam, c.x, c.y, w, h), Some(i));
            assert_eq!(pick_rock_in(&rocks, &cam, c.x, c.y - 400.0, w, h), None);
        }
        let mut empty = vec![mk(0.0, 0.0)];
        empty[0].item = None;
        let (c, _) = cam.project(empty[0].rock.pos, w, h).unwrap();
        assert_eq!(pick_rock_in(&empty, &cam, c.x, c.y, w, h), None);
    }
}

#[cfg(test)]
mod sticky_tests {
    use super::*;

    fn entry(cpu: f32) -> ProcEntry {
        ProcEntry {
            key: "local:quietthing".into(),
            name: "quietthing".into(),
            detail: String::new(),
            category: Category::Other,
            school: false,
            mem_mb: 500.0,
            mem_pct: 1.0,
            cpu,
            disk_pct: 0.0,
            procs: 1,
            pid: 7,
            conns: 0,
            countries: Vec::new(),
            fresh: Vec::new(),
        }
    }

    #[test]
    fn threshold_flapping_keeps_the_fish() {
        let mut st = Sticky::default();
        // CPU hovers around the 30% high-resource line (and the entry even vanishes sometimes).
        let mut shown = Vec::new();
        for i in 0..12 {
            let list = match i % 3 {
                0 => vec![entry(35.0)],
                1 => vec![entry(5.0)],
                _ => vec![],
            };
            shown.push(!st.filter(list).is_empty());
        }
        assert!(shown.iter().all(|s| *s), "{shown:?}");
        // Quiet for good: it finally leaves after the hold time.
        st.filter(vec![entry(35.0)]);
        let n = (0..20)
            .take_while(|_| !st.filter(vec![entry(1.0)]).is_empty())
            .count();
        assert_eq!(n as u32, HOLD_SAMPLES);
    }
}

#[cfg(test)]
mod hover_tests {
    use super::hold_or_pick;

    #[test]
    fn a_still_pointer_does_not_start_hover_on_a_new_target() {
        assert_eq!(hold_or_pick(None, Some(7u32), false), None);
        assert_eq!(hold_or_pick(None, Some(7u32), true), Some(7));
    }

    #[test]
    fn hover_stays_only_while_that_target_is_still_under_the_pointer() {
        assert_eq!(hold_or_pick(Some(7u32), Some(7), false), Some(7));
        assert_eq!(hold_or_pick(Some(7u32), Some(8), false), None);
        assert_eq!(hold_or_pick(Some(7u32), None, false), None);
        assert_eq!(hold_or_pick(Some(7u32), Some(8), true), Some(8));
    }
}
