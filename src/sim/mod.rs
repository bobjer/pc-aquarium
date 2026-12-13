//! Akvaryumun canlı tarafı: her program bir balık, her bağlantı bir baloncuk.
//!
//! RAM balığın boyunu, işlemci kullanımı yüzme hızını belirler. Balıklar hedeften hedefe
//! gezer, birbirlerinden ve kayalardan sakınır, köpekbalığından kaçar, yeme koşar.

use crate::fish::species::{species, Species, SpeciesId, SwimMode, ALL_SPECIES};
use crate::gfx::fishdraw::FishInstance;
use crate::gfx::renderer::BubbleInstance;
use crate::scene::env::{floor_height, Obstacle};
use crate::scene::{Camera, CAM_Z, SURFACE_Y};
use crate::sys::{Category, ProcEntry, Snapshot};
use crate::util::*;
use glam::{Vec2, Vec3};
use std::collections::HashMap;

pub const MAX_BUBBLES: usize = 420;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Entering,
    Roaming,
    Leaving,
}

pub struct Fish {
    pub id: u32,
    pub info: ProcEntry,
    pub species: SpeciesId,
    pub pos: Vec3,
    pub fwd: Vec3,
    pub speed: f32,
    /// Sağa-sola ve yukarı-aşağı dönüş hızı (rad/sn). Birden değişmezler: balığın eylemsizliği vardır.
    yaw_rate: f32,
    pitch_rate: f32,
    pub roll: f32,
    pub len: f32,
    pub target_len: f32,
    pub phase: f32,
    pub effort: f32,
    pub bend: f32,
    pub pect: f32,
    pub activity: f32,
    pub disk_activity: f32,
    pub state: State,
    pub age: f32,
    pub seed: u32,
    pub hover: f32,
    goal: Vec3,
    goal_timer: f32,
    /// Şimdiki hedefe ne zamandır gidildiği (sn).
    goal_age: f32,
    /// Balığın sevdiği yer (x: -1..1, y ve z: 0..1). Hedefler bunun çevresinde seçilir;
    /// böylece balıklar ortada toplanmaz, akvaryumun her yanına yayılır.
    home: [f32; 3],
    tint: [f32; 3],
    bubble_timer: f32,
    exhaust_timer: f32,
    burst: f32,
    /// Tür değiştiren balık bu kadar saniye daha parlar: göz dönüşümü kaçırmasın.
    glow: f32,
    flee_from: Vec3,
    pending_flags: Vec<u16>,
    pub school: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BubbleKind {
    Flag,
    Plain,
    Food,
}

pub struct Bubble {
    pub pos: Vec3,
    pub vel: Vec3,
    pub r: f32,
    pub cell: i32,
    pub age: f32,
    pub life: f32,
    pub phase: f32,
    pub kind: BubbleKind,
    pub pop: f32,
}

/// Bayrak hücresini ülke kodundan bulan işlev (atlas arayüz katmanında tutulur).
pub type FlagLookup<'a> = &'a mut dyn FnMut(u16) -> i32;

pub struct World {
    pub fish: Vec<Fish>,
    pub bubbles: Vec<Bubble>,
    pub time: f32,
    pub snapshot: Snapshot,
    pub hovered: Option<u32>,
    /// Vurgulanan ülke: bu ülkeye bağlantısı olan bütün balıklar parlar (paneldeki bayrak).
    pub highlight: Option<u16>,
    /// Son görüntülerde tür değiştiren programlar: (anahtar, yeni tür). Arayüz okuyup boşaltır.
    pub evolved: Vec<(String, SpeciesId)>,
    species: Vec<Species>,
    rng: Rng,
    obstacles: Vec<Obstacle>,
    anemone: Vec3,
    next_id: u32,
    by_key: HashMap<String, u32>,
    view: Camera,
    school_goal: Vec3,
    school_timer: f32,
    vent_timer: f32,
    first_snapshot: bool,
    /// Yumuşatılmış sistem yükü: akıntı ve bulanıklık bunlardan türetilir.
    pub cpu_smooth: f32,
    pub mem_smooth: f32,
}

/// Bu kadar bellek kullanan sıradan bir program da balina olur: "balina" en çok yer kaplayandır.
pub const WHALE_MB: f32 = 2000.0;

/// Çalışırken balinaya dönüşmüş bir program bunun altına inince eski türüne döner. Eşikten
/// düşüktür ki belleği 2 GB çevresinde oynayan program durmadan tür değiştirmesin.
pub const WHALE_BACK_MB: f32 = 1600.0;

/// Tanınmayan programların türleri: adın özetine göre hep aynısı seçilir.
const OTHERS: [SpeciesId; 7] = [
    SpeciesId::Bream,
    SpeciesId::BlueTang,
    SpeciesId::YellowTang,
    SpeciesId::Idol,
    SpeciesId::Bream,
    SpeciesId::Clown,
    SpeciesId::Bonito,
];

pub fn species_for(cat: Category, key: &str, mem_mb: f32) -> SpeciesId {
    let h = hash_str(key);
    let ordinary = matches!(
        cat,
        Category::Dev | Category::Chat | Category::Media | Category::Office | Category::Other
    );
    if mem_mb >= WHALE_MB && ordinary {
        return SpeciesId::Whale; // 2 GB'ı aşan her sıradan program balinadır
    }
    match cat {
        Category::Browser => SpeciesId::Whale,
        Category::Security => SpeciesId::Shark,
        Category::SystemHost => SpeciesId::Sardine,
        Category::Dev => SpeciesId::Bonito,
        Category::Chat => SpeciesId::Clown,
        Category::Media => {
            [SpeciesId::BlueTang, SpeciesId::YellowTang, SpeciesId::Idol][(h % 3) as usize]
        }
        Category::Office => SpeciesId::Bream,
        Category::Core => SpeciesId::Grouper,
        Category::Graphics => SpeciesId::Manta,
        Category::Other => OTHERS[(h % 7) as usize], // tanınmayan program hep aynı türü alır
    }
}

/// Yaşayan bir balığın, programının şimdiki belleğine göre olması gereken türü. Belleği büyüyüp
/// eşiği aşan program balinaya dönüşür; dönüşmüş olan, belleği `WHALE_BACK_MB` altına inene dek
/// balina kalır.
pub fn species_now(current: SpeciesId, cat: Category, key: &str, mem_mb: f32) -> SpeciesId {
    // Programın bellekten bağımsız, kendi türü. Tarayıcı gibi zaten balina olanlar geri dönmez.
    let own = species_for(cat, key, 0.0);
    if current == SpeciesId::Whale && own != SpeciesId::Whale && mem_mb >= WHALE_BACK_MB {
        SpeciesId::Whale
    } else {
        species_for(cat, key, mem_mb)
    }
}

/// Bu kadar bellek kullanan program, türünün temel boyundadır. Bellek, Görev Yöneticisi'nin
/// gösterdiği sayıdır (özel çalışma kümesi); ortak sayfalar sayılmadığı için değerler küçüktür.
pub const BASE_MB: f32 = 50.0;

fn target_len(sp: &Species, mem_mb: f32) -> f32 {
    let k = (mem_mb.max(0.25) / BASE_MB)
        .powf(0.3)
        .clamp(sp.beh.min_scale, sp.beh.max_scale);
    sp.beh.base_len * k
}

fn activity_for(cpu: f32) -> f32 {
    1.0 - (-cpu.max(0.0) / 8.0).exp()
}

/// Disk G/Ç yoğunluğu (0..100%) → derinlik tercihi (0 = derin/arka, 1 = ön cam/ekrana yakın).
fn disk_activity_for(disk_pct: f32) -> f32 {
    1.0 - (-disk_pct.max(0.0) / 10.0).exp()
}

/// Closest points between segments p1-q1 and p2-q2 (Ericson, Real-Time Collision Detection 5.1.9).
fn closest_points(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> (Vec3, Vec3) {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(r));
    let (s, t) = if a <= 1e-8 && e <= 1e-8 {
        (0.0, 0.0)
    } else if a <= 1e-8 {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(r);
        if e <= 1e-8 {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s = if denom > 1e-8 {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s, t)
        }
    };
    (p1 + d1 * s, p2 + d2 * t)
}

/// Hedefe "varıldı" sayılan uzaklık. Boyla doğru orantılı olsaydı balina için her hedef
/// hemen varılmış sayılır, balina saniyede birkaç kez hedef değiştirip titrerdi.
fn reach_radius(len: f32) -> f32 {
    (0.6 + len * 0.25).min(2.5)
}

/// En yüksek dönüş hızı (rad/sn): küçük balık kıvrak, balina ağırdır.
fn turn_limit(sp: &Species, len: f32) -> f32 {
    sp.beh.turn_rate / len.max(0.4).powf(0.55)
}

impl Fish {
    /// Balığın şu an yöneldiği hedef (tanılama ve sınamalar için).
    pub fn goal(&self) -> Vec3 {
        self.goal
    }
}

impl World {
    pub fn new(seed: u64, aspect: f32, obstacles: Vec<Obstacle>, anemone: Vec3) -> World {
        World {
            fish: Vec::new(),
            bubbles: Vec::new(),
            time: 0.0,
            snapshot: Snapshot::default(),
            hovered: None,
            highlight: None,
            evolved: Vec::new(),
            species: ALL_SPECIES.iter().map(|id| species(*id)).collect(),
            rng: Rng::new(seed),
            obstacles,
            anemone,
            next_id: 1,
            by_key: HashMap::new(),
            view: Camera::new(aspect, 0.0),
            school_goal: Vec3::new(0.0, 2.0, -3.0),
            school_timer: 0.0,
            vent_timer: 1.0,
            first_snapshot: true,
            cpu_smooth: 10.0,
            mem_smooth: 0.5,
        }
    }

    pub fn set_aspect(&mut self, aspect: f32) {
        self.view = Camera::new(aspect, 0.0);
    }

    /// Verilen derinlikte görüş alanının merkezi (y) ve yarı boyutları.
    fn frustum(&self, z: f32) -> (f32, f32, f32) {
        let (hw, hh) = self.view.half_extent(z);
        let t = (CAM_Z - z) / CAM_Z;
        let yc = lerp(self.view.pos.y, self.view.target.y, t);
        (yc, hw, hh)
    }

    fn pick_goal(
        &mut self,
        sp_index: usize,
        len: f32,
        around: Option<(Vec3, f32)>,
        home: Option<[f32; 3]>,
    ) -> Vec3 {
        let beh = self.species[sp_index].beh;
        for _ in 0..12 {
            let (x, y, z);
            if let Some((c, r)) = around {
                let o = self.rng.in_sphere() * r;
                x = c.x + o.x;
                z = (c.z + o.z * 0.7).clamp(beh.z_range.0, beh.z_range.1);
                y = c.y + o.y.abs() * 0.7 + 0.2;
            } else {
                // Yuvası olan balık onun çevresinde, olmayan (sürü) her yerde gezer.
                // Büyük balık yuvasından daha uzağa açılır: akvaryumu boydan boya geçer. Yoksa
                // dönüş çemberi yuvasının çevresine sığmaz ve aynı yerde dönüp durur.
                let big = saturate((len - 2.0) / 4.0);
                let (sx, sy, sz) = (
                    lerp(0.6, 1.4, big),
                    lerp(0.4, 0.6, big),
                    lerp(0.3, 0.6, big),
                );
                let (fx, fy, fz) = match home {
                    Some(h) => (
                        (h[0] + self.rng.sym() * sx).clamp(-1.0, 1.0),
                        (h[1] + self.rng.sym() * sy).clamp(0.0, 1.0),
                        (h[2] + self.rng.sym() * sz).clamp(0.0, 1.0),
                    ),
                    None => (self.rng.sym(), self.rng.f32(), self.rng.f32()),
                };
                z = lerp(beh.z_range.0, beh.z_range.1, fz);
                let (_, hw, _) = self.frustum(z);
                x = fx * (hw * 0.9 - len * 0.5).max(1.5);
                y = lerp(
                    crate::scene::FLOOR_Y + 0.6,
                    SURFACE_Y - 0.6,
                    lerp(beh.y_range.0, beh.y_range.1, fy),
                );
            }
            let (yc, _, hh) = self.frustum(z);
            let lo = (floor_height(x, z) + 0.45 + len * 0.3).max(yc - hh * 0.93);
            let hi = (SURFACE_Y - 0.5 - len * 0.25).min(yc + hh * 0.9);
            if hi <= lo {
                continue;
            }
            let p = Vec3::new(x, y.clamp(lo, hi), z);
            if self
                .obstacles
                .iter()
                .all(|o| o.pos.distance(p) > o.r + len * 0.6 + 0.3)
            {
                return p;
            }
        }
        Vec3::new(0.0, 1.0, -2.0)
    }

    fn spawn(&mut self, info: ProcEntry, entering: bool) {
        // Sürüye katılan her program sardalyadır; ötekiler ailesine göre tür alır.
        let sid = if info.school {
            SpeciesId::Sardine
        } else {
            species_for(info.category, &info.name, info.mem_mb)
        };
        let si = sid.index();
        let seed = (hash_str(&info.key) & 0xffff_ffff) as u32;
        let tlen = target_len(&self.species[si], info.mem_mb);
        let home = [
            hash2(seed as i32, 1, 11) * 2.0 - 1.0,
            hash2(seed as i32, 2, 11),
            hash2(seed as i32, 3, 11),
        ];
        let goal = if info.school {
            self.school_goal + self.rng.in_sphere() * 2.5
        } else {
            self.pick_goal(si, tlen, None, Some(home))
        };
        let (pos, fwd, state) = if entering {
            // Ekranın yan kenarının dışından yüzerek girer.
            let side = if self.rng.chance(0.5) { -1.0 } else { 1.0 };
            let (_, hw, _) = self.frustum(goal.z);
            let p = Vec3::new(side * (hw + tlen * 0.8 + 1.0), goal.y, goal.z);
            (p, Vec3::new(-side, 0.0, 0.0), State::Entering)
        } else {
            let a = self.rng.range(0.0, TAU);
            (
                goal,
                Vec3::new(a.cos(), 0.0, a.sin() * 0.4).normalize(),
                State::Roaming,
            )
        };
        let mut r = Rng::new(seed as u64);
        let tint = [
            1.0 + r.sym() * 0.07,
            1.0 + r.sym() * 0.06,
            1.0 + r.sym() * 0.07,
        ];
        let id = self.next_id;
        self.next_id += 1;
        self.by_key.insert(info.key.clone(), id);
        let school = info.school;
        let activity = activity_for(info.cpu);
        let disk_activity = disk_activity_for(info.disk_pct);
        let mut home = home;
        home[2] = lerp(0.18, 0.96, disk_activity);
        self.fish.push(Fish {
            id,
            info,
            species: sid,
            pos,
            fwd,
            speed: 0.5,
            yaw_rate: 0.0,
            pitch_rate: 0.0,
            roll: 0.0,
            len: if entering { tlen } else { tlen * 0.97 },
            target_len: tlen,
            phase: r.range(0.0, TAU),
            effort: 0.5,
            bend: 0.0,
            pect: r.range(0.0, TAU),
            activity,
            disk_activity,
            state,
            age: 0.0,
            seed,
            hover: 0.0,
            goal: if entering {
                goal
            } else {
                goal + Vec3::new(a_small(&mut r), 0.0, 0.0)
            },
            goal_timer: r.range(2.0, 9.0),
            goal_age: 0.0,
            home,
            tint,
            bubble_timer: r.range(1.0, 7.0),
            exhaust_timer: r.range(0.0, 2.0),
            burst: 0.0,
            glow: 0.0,
            flee_from: Vec3::ZERO,
            pending_flags: Vec::new(),
            school,
        });
    }

    /// Yeni sistem görüntüsünü balıklara yansıtır: doğanlar girer, kapananlar yüzüp gider.
    pub fn apply_snapshot(&mut self, snap: Snapshot) {
        let first = self.first_snapshot;
        self.first_snapshot = false;
        let mut seen: HashMap<&str, ()> = HashMap::with_capacity(snap.entries.len());
        for e in &snap.entries {
            seen.insert(e.key.as_str(), ());
        }
        // Artık olmayan programların balıkları ayrılır.
        for f in &mut self.fish {
            if f.state != State::Leaving && !seen.contains_key(f.info.key.as_str()) {
                f.state = State::Leaving;
                f.burst = 0.0;
            }
        }
        self.by_key.retain(|k, _| seen.contains_key(k.as_str()));
        // Bu görüntüde tür değiştiren balıkların yeri ve boyu: kabarcık bulutu için.
        let mut changed: Vec<(Vec3, f32)> = Vec::new();
        for e in &snap.entries {
            match self.by_key.get(&e.key).copied() {
                Some(id) => {
                    if let Some(f) = self.fish.iter_mut().find(|f| f.id == id) {
                        // Tür yalnızca doğarken seçilseydi, küçükken açılıp sonradan büyüyen program
                        // hiç balina olamazdı. Sürü üyeleri sardalya kalır.
                        let now = if f.school {
                            f.species
                        } else {
                            species_now(f.species, e.category, &e.name, e.mem_mb)
                        };
                        if now != f.species {
                            f.species = now;
                            let beh = &self.species[now.index()].beh;
                            // Model değişir ama boy sıçramaz: yeni tür eski boydan başlar, hedefine
                            // doğru büyür ya da küçülür. Yalnızca yeni türün sınırlarına çekilir.
                            f.len = f
                                .len
                                .clamp(beh.base_len * beh.min_scale, beh.base_len * beh.max_scale);
                            // Yeni türün gezdiği derinliğe gitsin diye hedefi hemen yenilenir.
                            f.goal_timer = 0.0;
                            f.glow = 3.5;
                            changed.push((f.pos, f.len));
                            self.evolved.push((e.key.clone(), now));
                        }
                        let sp = &self.species[f.species.index()];
                        f.target_len = target_len(sp, e.mem_mb);
                        f.activity = lerp(f.activity, activity_for(e.cpu), 0.6);
                        f.disk_activity = lerp(f.disk_activity, disk_activity_for(e.disk_pct), 0.5);
                        f.home[2] = lerp(0.18, 0.96, f.disk_activity);
                        for c in &e.fresh {
                            if f.pending_flags.len() < 4 {
                                f.pending_flags.push(*c);
                            }
                        }
                        f.info = e.clone();
                    }
                }
                None => self.spawn(e.clone(), !first),
            }
        }
        // Dönüşüm bir kabarcık bulutunun içinde olur: model değişimi göze batmaz.
        for (pos, len) in changed {
            for _ in 0..(18 + (len * 4.0) as usize).min(44) {
                let o = self.rng.in_sphere() * (0.4 + len * 0.3);
                let r = self.rng.range(0.07, 0.22);
                self.plain_bubble(pos + o, r);
            }
        }
        self.snapshot = snap;
    }

    /// Yem at: tıklanan noktaya birkaç tane serpilir.
    pub fn feed(&mut self, at: Vec3) {
        for _ in 0..6 {
            let o = self.rng.in_sphere() * 0.45;
            self.bubbles.push(Bubble {
                pos: at + o,
                vel: Vec3::new(
                    self.rng.sym() * 0.15,
                    -self.rng.range(0.35, 0.6),
                    self.rng.sym() * 0.1,
                ),
                r: self.rng.range(0.05, 0.085),
                cell: -1,
                age: 0.0,
                life: 40.0,
                phase: self.rng.range(0.0, TAU),
                kind: BubbleKind::Food,
                pop: 0.0,
            });
        }
    }

    /// Ürküt: noktanın yakınındaki balıklar hızla kaçışır.
    pub fn startle(&mut self, at: Vec3, radius: f32) {
        for f in &mut self.fish {
            let d = Vec2::new(f.pos.x - at.x, f.pos.y - at.y).length();
            if d < radius + f.len * 0.5 && f.state == State::Roaming && f.len < 4.0 {
                f.burst = 1.1 + 0.6 * (1.0 - d / (radius + f.len * 0.5));
                f.flee_from = Vec3::new(at.x, at.y, f.pos.z);
            }
        }
        for _ in 0..10 {
            let o = self.rng.in_sphere() * 0.5;
            let r = self.rng.range(0.03, 0.08);
            self.plain_bubble(at + o, r);
        }
    }

    /// One bubble from the top of a growing disk rock; `spread` is the horizontal scatter.
    pub fn rock_bubble(&mut self, top: Vec3, spread: f32) {
        let o = Vec3::new(self.rng.sym() * spread, 0.0, self.rng.sym() * spread * 0.5);
        let r = self.rng.range(0.04, 0.1);
        self.plain_bubble(top + o, r);
    }

    fn plain_bubble(&mut self, pos: Vec3, r: f32) {
        if self.bubbles.len() >= MAX_BUBBLES {
            return;
        }
        let phase = self.rng.range(0.0, TAU);
        self.bubbles.push(Bubble {
            pos,
            vel: Vec3::new(0.0, 0.6 + r * 6.0, 0.0),
            r,
            cell: -1,
            age: 0.0,
            life: 60.0,
            phase,
            kind: BubbleKind::Plain,
            pop: 0.0,
        });
    }

    pub fn update(&mut self, dt: f32, flag_cell: FlagLookup) {
        let dt = dt.clamp(0.0, 0.1);
        if dt <= 0.0 {
            return;
        }
        // Zaman yalnızca salınım evreleri için kullanılır; duyarlık yitmesin diye sarılır.
        self.time = (self.time + dt) % 32768.0;
        let t = self.time;
        self.cpu_smooth = lerp(self.cpu_smooth, self.snapshot.cpu_total, damp(0.5, dt));
        if self.snapshot.mem_total_gb > 0.0 {
            self.mem_smooth = lerp(
                self.mem_smooth,
                self.snapshot.mem_used_gb / self.snapshot.mem_total_gb,
                damp(0.5, dt),
            );
        }

        // Sürünün ortak hedefi yavaşça gezer.
        self.school_timer -= dt;
        if self.school_timer <= 0.0 || self.school_goal.distance(self.school_center()) < 2.0 {
            self.school_goal = self.pick_goal(SpeciesId::Sardine.index(), 2.5, None, None);
            self.school_timer = self.rng.range(9.0, 18.0);
        }

        // --- Yönelim: önce herkes için istenen yön ve hız hesaplanır -----------
        let n = self.fish.len();
        // (istenen yön, istenen hız, dönüş çarpanı)
        let mut steer: Vec<(Vec3, f32, f32)> = Vec::with_capacity(n);
        let food: Vec<(usize, Vec3)> = self
            .bubbles
            .iter()
            .enumerate()
            .filter(|(_, b)| b.kind == BubbleKind::Food && b.pop == 0.0)
            .map(|(i, b)| (i, b.pos))
            .collect();
        for i in 0..n {
            let f = &self.fish[i];
            let sp = &self.species[f.species.index()];
            let beh = &sp.beh;
            // Derinlik yönü bastırılır: balıklar çoğunlukla yandan görünür, kameraya dümdüz
            // yüzen balık (özellikle balina) karanlık bir top gibi görünürdü.
            let to_goal = f.goal - f.pos;
            let mut dir = Vec3::new(to_goal.x, to_goal.y, to_goal.z * 0.6).normalize_or_zero();
            let mut speed_k = 1.0;

            if f.state == State::Leaving {
                let side = if f.pos.x >= 0.0 { 1.0 } else { -1.0 };
                steer.push((
                    Vec3::new(side, 0.05, -0.1).normalize(),
                    beh.speed_max * f.len * 1.5,
                    1.5,
                ));
                continue;
            }

            // Yem: en yakın taneye yönel.
            if f.len < 5.0 && f.burst <= 0.0 {
                let mut best: Option<(f32, Vec3)> = None;
                for (_, p) in &food {
                    let d = p.distance(f.pos);
                    if d < 11.0 && best.map(|b| d < b.0).unwrap_or(true) {
                        best = Some((d, *p));
                    }
                }
                if let Some((d, p)) = best {
                    dir = (p - (f.pos + f.fwd * f.len * 0.45)).normalize_or_zero();
                    speed_k = 1.6 + 0.8 * (1.0 - d / 11.0);
                }
            }

            let mut push = Vec3::ZERO;
            let mut coh = Vec3::ZERO;
            let mut ali = Vec3::ZERO;
            let mut near = 0.0;
            for j in 0..n {
                if j == i {
                    continue;
                }
                let o = &self.fish[j];
                let d = f.pos - o.pos;
                let dist = d.length();
                if dist < 1e-4 {
                    continue;
                }
                // Ayrılma: çarpışmamak için.
                // Küçük balık büyüğe yol verir; büyük balık küçüğü pek umursamaz.
                let range = if f.school && o.school {
                    0.42 * (f.len + o.len)
                } else {
                    (f.len + o.len) * 0.36 + 0.25
                };
                if dist < range {
                    push += d / dist
                        * ((range - dist) / range)
                        * (o.len / f.len).clamp(0.25, 3.0)
                        * 2.4;
                }
                // Yırtıcıdan kaçış.
                let osp = &self.species[o.species.index()];
                if osp.beh.predator && beh.timid > 0.0 && o.len > f.len * 1.5 {
                    let fear = 2.5 + o.len;
                    if dist < fear {
                        let ahead = o.fwd.dot(d / dist).max(0.0);
                        push += d / dist * (1.0 - dist / fear) * beh.timid * (1.2 + 2.0 * ahead);
                        speed_k = speed_k.max(1.0 + 1.2 * (1.0 - dist / fear) * beh.timid);
                    }
                }
                // Sürü: aynı türden yakındakilerle hizalan ve bir arada kal.
                if o.species == f.species && beh.schooling > 0.0 {
                    let reach = if f.school { 2.4 } else { 5.0 };
                    if dist < reach {
                        coh += o.pos;
                        ali += o.fwd;
                        near += 1.0;
                    }
                }
            }
            if near > 0.0 {
                let center = coh / near;
                let w = beh.schooling;
                dir += (center - f.pos).normalize_or_zero() * 0.55 * w
                    + (ali / near).normalize_or_zero() * 0.9 * w;
            }
            dir += push;

            // Kayalar ve mercanlar.
            for o in &self.obstacles {
                let d = f.pos - o.pos;
                let dist = d.length();
                let range = o.r + f.len * 0.55 + 0.4;
                if dist < range && dist > 1e-4 {
                    dir += d / dist * ((range - dist) / range) * 3.2;
                }
            }
            // Taban, yüzey ve görüş alanının kenarları. Ağır dönen balık duvarı geç fark ederse
            // dışarı taşar; bu yüzden sınırlar balığın dönüş yarıçapı kadar ilerisinden yoklanır.
            // Yoklama kısa tutulur: uzun olsaydı duvara yakın bir hedefe giden büyük balık, hedefe
            // varmadan geri itilir, sonra yeniden hedefe döner ve böyle gidip gelirdi.
            let radius = f.speed / turn_limit(sp, f.len).max(0.05);
            let probe = f.pos + f.fwd * (radius * 0.8).min(2.5);
            let (yc, hw, hh) = self.frustum(probe.z);
            let mut edge = 0.0;
            let floor = (floor_height(probe.x, probe.z) + 0.3 + f.len * 0.22).max(yc - hh * 0.96);
            let low = floor + 0.9 - probe.y.min(f.pos.y);
            if low > 0.0 {
                dir.y += low * 1.6;
            }
            let top = (SURFACE_Y - 0.3 - f.len * 0.2).min(yc + hh * 0.9 - f.len * 0.14);
            let high = probe.y.max(f.pos.y) - (top - 0.6);
            if high > 0.0 {
                dir.y -= high * 1.6;
                edge += high * 0.3;
            }
            if f.state == State::Roaming {
                let lim = (hw * 0.95 - f.len * 0.45).max(1.0);
                let over = probe.x.abs().max(f.pos.x.abs()) - lim;
                if over > 0.0 {
                    let side = if probe.x.abs() > f.pos.x.abs() {
                        probe.x.signum()
                    } else {
                        f.pos.x.signum()
                    };
                    dir.x -= side * over * 2.0;
                    edge += over * 0.3;
                }
                let target_z = lerp(
                    beh.z_range.0,
                    beh.z_range.1,
                    lerp(0.18, 0.96, f.disk_activity),
                );
                dir.z += (target_z - f.pos.z).clamp(-3.0, 3.0) * 0.22;
                let far = probe.z.max(f.pos.z) - (beh.z_range.1 + 0.3);
                if far > 0.0 {
                    dir.z -= far * 1.2;
                    edge += far * 0.25;
                }
                let near_z = (beh.z_range.0 - 0.3) - probe.z.min(f.pos.z);
                if near_z > 0.0 {
                    dir.z += near_z * 1.2;
                }
            }
            // Duvara yaklaşan balık biraz yavaşlar: dönmesi kolaylaşır.
            speed_k *= 1.0 - 0.25 * edge.min(1.0);
            // Ürkme: kaynağından uzağa fırla.
            if f.burst > 0.0 {
                let away = (f.pos - f.flee_from).normalize_or_zero();
                dir = dir * 0.25 + away * 2.0 + Vec3::new(0.0, 0.0, -0.3);
                speed_k = speed_k.max(2.6);
            }

            let mut dir = dir.normalize_or_zero();
            if dir == Vec3::ZERO {
                dir = f.fwd;
            }
            // Balıklar dik yüzmez: yunuslama açısı sınırlıdır.
            let max_pitch = if f.len > 3.0 { 0.28 } else { 0.6 };
            let horiz = Vec2::new(dir.x, dir.z).length().max(1e-4);
            let pitch = (dir.y / horiz).atan().clamp(-max_pitch, max_pitch);
            dir = Vec3::new(
                dir.x / horiz * pitch.cos(),
                pitch.sin(),
                dir.z / horiz * pitch.cos(),
            );

            let vary = 0.82 + 0.36 * vnoise2(t * 0.13 + (f.seed & 1023) as f32, 3.7, f.seed);
            let cruise = lerp(beh.speed_idle, beh.speed_max, f.activity) * f.len * vary;
            let cap = beh.speed_max * f.len * 1.25;
            steer.push((
                dir,
                (cruise * speed_k).min(cap.max(cruise)),
                1.0 + 0.6 * edge.min(1.0),
            ));
        }

        // --- Hareket ve canlandırma -------------------------------------------------
        let anemone = self.anemone;
        let mut new_goals: Vec<usize> = Vec::new();
        let mut emit: Vec<(Vec3, u16, f32)> = Vec::new();
        let mut exhaust: Vec<(Vec3, f32)> = Vec::new();
        for (i, f) in self.fish.iter_mut().enumerate() {
            let sp = &self.species[f.species.index()];
            let beh = &sp.beh;
            let (want, want_speed, turn_boost) = steer[i];
            f.age += dt;
            f.burst = (f.burst - dt).max(0.0);
            f.glow = (f.glow - dt).max(0.0);
            f.len = lerp(f.len, f.target_len, damp(0.6, dt));

            // Dönüş hızı boyla ters orantılıdır: küçük balık kıvrak, balina ağırdır.
            let mut max_turn = turn_limit(sp, f.len) * turn_boost;
            if f.burst > 0.0 {
                max_turn *= 2.5;
            }
            // Dönüş hızının kendisi de birden değişmez: balığın eylemsizliği vardır ve bu, boy
            // büyüdükçe artar. İstenen yön bir anda değişse bile (yeni hedef, başka bir balıktan
            // sakınma) balina yumuşak bir yay çizerek döner; sağa-sola titremez.
            let mut response = (7.0 / f.len.max(0.5).powf(0.8)).clamp(0.9, 12.0);
            if f.burst > 0.0 {
                response = response.max(8.0);
            }
            // Düzeltme kazancı eylemsizliğe göre seçilir: böylece yön hedefi aşıp geri dönmez.
            let gain = (response / 4.0).min(2.2);
            // Sağa-sola dönüş ile yukarı-aşağı eğilme ayrı ayrı yapılır. Tek bir "en kısa yol"
            // dönüşü, geri dönen balığı dikine takla attırırdı; gerçek balık yatay döner.
            let max_pitch = if f.burst > 0.0 {
                0.8
            } else if f.len > 3.0 {
                0.28
            } else {
                0.6
            };
            let yaw0 = f.fwd.z.atan2(f.fwd.x);
            let pitch0 = f.fwd.y.clamp(-1.0, 1.0).asin();
            let dyaw = wrap_angle(want.z.atan2(want.x) - yaw0);
            let dpitch = want.y.clamp(-1.0, 1.0).asin().clamp(-max_pitch, max_pitch) - pitch0;
            let ang = dyaw.abs().max(dpitch.abs());
            f.yaw_rate = lerp(
                f.yaw_rate,
                (dyaw * gain).clamp(-max_turn, max_turn),
                damp(response, dt),
            );
            f.pitch_rate = lerp(
                f.pitch_rate,
                (dpitch * gain).clamp(-max_turn * 0.7, max_turn * 0.7),
                damp(response, dt),
            );
            let yaw = yaw0 + f.yaw_rate * dt;
            let bound = max_pitch.max(pitch0.abs());
            let pitch = (pitch0 + f.pitch_rate * dt).clamp(-bound, bound);
            f.fwd = Vec3::new(
                pitch.cos() * yaw.cos(),
                pitch.sin(),
                pitch.cos() * yaw.sin(),
            );
            // Artı değer: balık kendi sağına dönüyor.
            let turn = f.yaw_rate;

            // Keskin dönüşte balık yavaşlar (büyük balık daha çok): dönüş çemberi daralır.
            // Hız da boya göre ağırlaşır: balina yavaş hızlanır, yavaş durur.
            let slow = 1.0 - lerp(0.35, 0.5, saturate((f.len - 2.0) / 4.0)) * (ang / 1.6).min(1.0);
            let accel = (if want_speed > f.speed { 2.4 } else { 1.1 }) / f.len.max(1.0).powf(0.45);
            let prev_speed = f.speed;
            f.speed = lerp(f.speed, want_speed * slow, damp(accel, dt));
            f.pos += f.fwd * f.speed * dt;

            // Kuyruk vuruşu kat edilen yola bağlıdır; duran balık da hafifçe kıpırdar.
            let beat = f.speed / (sp.swim.stride * f.len) + 0.3;
            f.phase = (f.phase + TAU * beat * dt) % (TAU * 64.0);
            let max_abs = beh.speed_max * f.len;
            let surge = ((f.speed - prev_speed) / dt / max_abs.max(0.1)).max(0.0);
            let effort =
                (0.42 + 0.7 * (f.speed / max_abs.max(0.1)).min(1.3) + 0.5 * surge.min(1.5))
                    .min(1.5);
            f.effort = lerp(f.effort, effort, damp(4.0, dt));
            let curvature = (turn * f.len / f.speed.max(0.25 * f.len)).clamp(-1.5, 1.5);
            f.bend = lerp(f.bend, curvature, damp(5.0, dt));
            f.roll = lerp(f.roll, (turn * 0.28).clamp(-0.5, 0.5), damp(3.0, dt));
            let scull = 2.2 + 3.5 * (1.0 - (f.speed / max_abs.max(0.1)).min(1.0));
            f.pect += scull * dt;
            let lit = Some(f.id) == self.hovered
                || f.glow > 0.0
                || self
                    .highlight
                    .map(|c| f.info.countries.iter().any(|x| x.0 == c))
                    .unwrap_or(false);
            let target_hover = if lit { 1.0 } else { 0.0 };
            f.hover = lerp(f.hover, target_hover, damp(9.0, dt));

            match f.state {
                State::Entering => {
                    let (_, hw, _) = {
                        let (hw, hh) = self.view.half_extent(f.pos.z);
                        (0.0, hw, hh)
                    };
                    if f.pos.x.abs() < hw * 0.85 || f.age > 12.0 {
                        f.state = State::Roaming;
                    }
                }
                State::Roaming => {
                    f.goal_timer -= dt;
                    f.goal_age += dt;
                    if f.school {
                        // Sürü üyeleri ortak hedefin çevresinde kendi yerlerini korur.
                        let h = f.seed as f32 * 0.001;
                        let off = Vec3::new(
                            (h * 1.3 + t * 0.21).sin(),
                            (h * 2.1 + t * 0.17).sin() * 0.55,
                            (h * 1.7 + t * 0.19).cos() * 0.8,
                        ) * 2.1;
                        f.goal = self.school_goal + off;
                    } else {
                        // Hedef, balığın dönüş çemberinin içinde ve yanında/arkasında kalıyorsa balık
                        // ona hiç varamaz; çevresinde daire çizip durur. O zaman yeni hedef seçilir
                        // (birkaç saniyede bir en çok bir kez: art arda hedef değiştirmesin).
                        let to = f.goal - f.pos;
                        let dist = to.length();
                        let radius = f.speed / turn_limit(sp, f.len).max(0.05);
                        let off_course = dist > 1e-3 && f.fwd.dot(to / dist) < 0.5;
                        let orbiting = f.goal_age > 4.0 && off_course && dist < radius * 1.8;
                        if f.goal_timer <= 0.0 || dist < reach_radius(f.len) || orbiting {
                            new_goals.push(i);
                        }
                    }
                }
                State::Leaving => {}
            }

            // Bağlantı baloncukları: ağızdan çıkar.
            let mouth = f.pos + f.fwd * f.len * 0.48;
            if f.state != State::Leaving {
                if let Some(c) = f.pending_flags.pop() {
                    emit.push((mouth, c, f.len));
                    f.bubble_timer = f.bubble_timer.max(1.5);
                } else if !f.info.countries.is_empty() {
                    f.bubble_timer -= dt;
                    if f.bubble_timer <= 0.0 {
                        // Bağlantısı çok olan daha sık baloncuk çıkarır.
                        let total: u32 = f.info.countries.iter().map(|c| c.1).sum();
                        let mut pick =
                            (hash_u32(f.seed ^ (t * 1000.0) as u32) % total.max(1)) as i64;
                        let mut code = f.info.countries[0].0;
                        for (c, k) in &f.info.countries {
                            pick -= *k as i64;
                            if pick < 0 {
                                code = *c;
                                break;
                            }
                        }
                        emit.push((mouth, code, f.len));
                        f.bubble_timer = (9.0 / (total as f32).sqrt().max(1.0)).clamp(2.2, 9.0)
                            * (0.7 + 0.6 * hash2(f.id as i32, (t * 10.0) as i32, 5));
                    }
                }
                // İşlemciyi yoran program "soluk soluğa" kalır: solungaçlardan küçük kabarcıklar.
                if f.activity > 0.5 {
                    f.exhaust_timer -= dt * (f.activity - 0.3) * 3.0;
                    if f.exhaust_timer <= 0.0 {
                        f.exhaust_timer = 0.35;
                        exhaust.push((
                            f.pos + f.fwd * f.len * 0.25 + Vec3::Y * f.len * 0.05,
                            (0.02 + f.len * 0.012).min(0.07),
                        ));
                    }
                }
            }
            let _ = anemone;
        }
        for i in new_goals {
            let (si, len, is_clown, home, pos, fwd) = {
                let f = &self.fish[i];
                (
                    f.species.index(),
                    f.len,
                    f.species == SpeciesId::Clown,
                    f.home,
                    f.pos,
                    f.fwd,
                )
            };
            // Palyaço balıkları anemondan pek uzaklaşmaz.
            let around = if is_clown && self.rng.chance(0.8) {
                Some((self.anemone, 2.6))
            } else {
                None
            };
            // Birkaç aday arasından, yeterince uzakta ve balığın önüne düşen seçilir. Böylece
            // balık olduğu yerde dönüp durmaz; özellikle büyük balıklar uzun yaylar çizer.
            let min_dist = (len * 0.9).max(3.0);
            let turn_weight = (len / 4.0).clamp(0.2, 1.5);
            let mut best: Option<(f32, Vec3)> = None;
            for _ in 0..6 {
                let g = self.pick_goal(si, len, around, Some(home));
                let to = g - pos;
                let dist = to.length();
                let ahead = if dist > 1e-3 {
                    fwd.dot(to / dist)
                } else {
                    -1.0
                };
                let mut score = ahead * turn_weight + dist.min(12.0) / 12.0;
                if dist < min_dist {
                    score -= 2.0;
                }
                if best.map(|b| score > b.0).unwrap_or(true) {
                    best = Some((score, g));
                }
            }
            let g = best.map(|b| b.1).unwrap_or(pos);
            let wait = self.rng.range(8.0, 19.0);
            let f = &mut self.fish[i];
            f.goal = g;
            f.goal_timer = wait;
            f.goal_age = 0.0;
        }
        for (pos, code, len) in emit {
            if self.bubbles.len() >= MAX_BUBBLES {
                break;
            }
            let cell = flag_cell(code);
            let r = (0.17 + len * 0.035).min(0.36) * self.rng.range(0.9, 1.1);
            let phase = self.rng.range(0.0, TAU);
            self.bubbles.push(Bubble {
                pos,
                vel: Vec3::new(0.0, 0.5, 0.0),
                r,
                cell,
                age: 0.0,
                life: 60.0,
                phase,
                kind: BubbleKind::Flag,
                pop: 0.0,
            });
        }
        for (pos, r) in exhaust {
            self.plain_bubble(pos, r);
        }

        self.resolve_overlaps();

        // Görüş alanından çıkan ayrılmış balıklar silinir.
        let view = &self.view;
        self.fish.retain(|f| {
            if f.state != State::Leaving {
                return true;
            }
            let (hw, _) = view.half_extent(f.pos.z);
            f.pos.x.abs() < hw + f.len + 2.0 && f.age < 3600.0
        });

        // Kumdan sızan hava kabarcıkları.
        self.vent_timer -= dt;
        if self.vent_timer <= 0.0 {
            self.vent_timer = self.rng.range(0.12, 0.6);
            let vents = [
                Vec3::new(-6.2, 0.0, -7.0),
                Vec3::new(8.6, 0.0, -9.5),
                Vec3::new(1.0, 0.0, -13.0),
            ];
            let v = vents[self.rng.below(vents.len())];
            let p = Vec3::new(
                v.x + self.rng.sym() * 0.15,
                floor_height(v.x, v.z) + 0.05,
                v.z + self.rng.sym() * 0.15,
            );
            let r = self.rng.range(0.02, 0.06);
            self.plain_bubble(p, r);
        }

        // --- Baloncuklar ve yem -------------------------------------------------------
        let current = self.current();
        let mut eaten: Vec<usize> = Vec::new();
        for (bi, b) in self.bubbles.iter_mut().enumerate() {
            b.age += dt;
            if b.pop > 0.0 {
                b.pop += dt * 6.0;
                continue;
            }
            match b.kind {
                BubbleKind::Food => {
                    b.vel.x = lerp(
                        b.vel.x,
                        current * 0.25 + (t * 1.3 + b.phase).sin() * 0.1,
                        damp(1.0, dt),
                    );
                    let floor = floor_height(b.pos.x, b.pos.z) + b.r;
                    if b.pos.y > floor {
                        b.pos += b.vel * dt;
                    } else {
                        b.pos.y = floor;
                        b.life = b.life.min(b.age + 7.0);
                    }
                    for f in &self.fish {
                        if f.len < 5.0
                            && (f.pos + f.fwd * f.len * 0.46).distance(b.pos) < 0.12 + f.len * 0.1
                        {
                            eaten.push(bi);
                            break;
                        }
                    }
                }
                _ => {
                    // Büyük kabarcık hızlı yükselir; yükselirken sağa sola yalpalar.
                    let rise = 0.75 + b.r * 2.6;
                    b.vel.y = lerp(b.vel.y, rise, damp(2.5, dt));
                    let wob = b.r.min(0.25) * 1.6;
                    b.vel.x = (t * 2.3 + b.phase).sin() * wob + current * 0.35;
                    b.vel.z = (t * 1.9 + b.phase * 1.7).cos() * wob * 0.5;
                    b.pos += b.vel * dt;
                    if b.pos.y > SURFACE_Y - b.r * 0.6 {
                        b.pop = 0.001;
                    }
                }
            }
            if b.age > b.life {
                b.pop = b.pop.max(0.001);
            }
        }
        for bi in eaten {
            self.bubbles[bi].pop = 0.5;
        }
        self.bubbles.retain(|b| b.pop < 1.0);
    }

    fn school_center(&self) -> Vec3 {
        let mut c = Vec3::ZERO;
        let mut n = 0.0;
        for f in &self.fish {
            if f.school && f.state == State::Roaming {
                c += f.pos;
                n += 1.0;
            }
        }
        if n > 0.0 {
            c / n
        } else {
            Vec3::splat(1e6)
        }
    }

    /// Akıntı gücü: işlemci ne kadar doluysa su o kadar hareketli.
    pub fn current(&self) -> f32 {
        0.12 + 0.88 * smoothstep(5.0, 85.0, self.cpu_smooth)
    }

    /// Bulanıklık: bellek dolmaya yaklaştıkça su bulanır.
    pub fn turbidity(&self) -> f32 {
        smoothstep(0.72, 0.97, self.mem_smooth)
    }

    /// Refills `lists` (one Vec per species) in place, reusing the allocations of the last frame.
    /// Hard body separation after integration: steering alone lets fast/long fish slide through
    /// each other. Each body is a segment along `fwd` (about 80% of its length) with a radius of
    /// ~13% of its length; overlapping pairs are pushed apart along the closest-point normal,
    /// the smaller fish moving more. ponytail: O(n^2), fine for the ~100 fish cap.
    fn resolve_overlaps(&mut self) {
        let n = self.fish.len();
        for i in 0..n {
            for j in i + 1..n {
                let (a, b) = (&self.fish[i], &self.fish[j]);
                if a.state == State::Leaving || b.state == State::Leaving {
                    continue;
                }
                let (ha, hb) = (a.fwd * a.len * 0.4, b.fwd * b.len * 0.4);
                let (pa, pb) = closest_points(a.pos - ha, a.pos + ha, b.pos - hb, b.pos + hb);
                let d = pa - pb;
                let dist = d.length();
                let min = (a.len + b.len) * 0.13;
                if dist >= min {
                    continue;
                }
                let normal = if dist > 1e-4 { d / dist } else { Vec3::Y };
                let over = min - dist;
                // Lighter (shorter) fish gets pushed more.
                let wa = b.len / (a.len + b.len);
                self.fish[i].pos += normal * over * wa;
                self.fish[j].pos -= normal * over * (1.0 - wa);
            }
        }
    }

    pub fn fish_instances(&self, lists: &mut Vec<Vec<FishInstance>>) {
        lists.resize_with(ALL_SPECIES.len(), Vec::new);
        lists.iter_mut().for_each(Vec::clear);
        for f in &self.fish {
            let right0 = f.fwd.cross(Vec3::Y).normalize_or_zero();
            let up0 = right0.cross(f.fwd);
            let up = up0 * f.roll.cos() + right0 * f.roll.sin();
            let sp = &self.species[f.species.index()];
            // Balina ve vatoz dönerken gövdelerini daha az büker.
            let bend = if sp.swim.mode == SwimMode::Lateral {
                f.bend
            } else {
                f.bend * 0.5
            };
            lists[f.species.index()].push(FishInstance::new(
                f.pos,
                f.fwd,
                up,
                f.len,
                [f.phase, f.effort, bend, f.pect],
                [f.tint[0], f.tint[1], f.tint[2], f.hover],
            ));
        }
    }

    pub fn bubble_instances(&self, out: &mut Vec<BubbleInstance>) {
        out.clear();
        out.extend(self.bubbles.iter().map(|b| {
            let fade_in = smoothstep(0.0, 0.25, b.age);
            let (r, alpha) = if b.pop > 0.0 {
                (b.r * (1.0 + 0.5 * b.pop), (1.0 - b.pop).max(0.0))
            } else {
                (b.r * (0.5 + 0.5 * fade_in), 1.0)
            };
            BubbleInstance {
                pos_r: [b.pos.x, b.pos.y, b.pos.z, r],
                par: [
                    b.cell as f32,
                    alpha,
                    b.phase,
                    if b.kind == BubbleKind::Food { 1.0 } else { 0.0 },
                ],
            }
        }));
    }

    /// Fare imlecinin altındaki balığı bulur (kameraya en yakın olanı).
    pub fn pick(&self, cam: &Camera, px: f32, py: f32, w: f32, h: f32) -> Option<u32> {
        let mut best: Option<(f32, u32)> = None;
        for f in &self.fish {
            let Some((c, depth)) = cam.project(f.pos, w, h) else {
                continue;
            };
            let px_per_unit = h / (2.0 * depth * (cam.fov_y * 0.5).tan());
            // Balığın ekrandaki izdüşümü: boyu yönüne göre kısalır.
            let along = Vec2::new(f.fwd.dot(cam.right()), -f.fwd.dot(cam.up()));
            let half_len = (f.len * 0.5 * px_per_unit * along.length()).max(9.0);
            let half_h = (f.len * 0.17 * px_per_unit).max(9.0);
            let axis = if along.length() > 0.05 {
                along.normalize()
            } else {
                Vec2::X
            };
            let d = Vec2::new(px - c.x, py - c.y);
            let (lx, ly) = (d.dot(axis), d.dot(Vec2::new(-axis.y, axis.x)));
            if (lx / (half_len + 4.0)).powi(2) + (ly / (half_h + 4.0)).powi(2) <= 1.0
                && best.map(|b| depth < b.0).unwrap_or(true)
            {
                best = Some((depth, f.id));
            }
        }
        best.map(|b| b.1)
    }

    pub fn fish_by_id(&self, id: u32) -> Option<&Fish> {
        self.fish.iter().find(|f| f.id == id)
    }
}

fn a_small(r: &mut Rng) -> f32 {
    r.sym() * 0.01
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::demo::Demo;

    fn entry(key: &str, cat: Category, mem_mb: f32, cpu: f32) -> ProcEntry {
        ProcEntry {
            key: key.to_string(),
            name: format!("{key}.exe"),
            detail: String::new(),
            category: cat,
            school: false,
            mem_mb,
            mem_pct: 0.0,
            cpu,
            disk_pct: 0.0,
            procs: 1,
            pid: 1,
            conns: 0,
            countries: Vec::new(),
            fresh: Vec::new(),
        }
    }

    fn snapshot(entries: Vec<ProcEntry>) -> Snapshot {
        Snapshot {
            entries,
            cpu_total: 10.0,
            mem_used_gb: 8.0,
            mem_total_gb: 16.0,
            proc_count: 10,
            conn_count: 0,
            load: None,
            ncpu: 0,
            hosts: Vec::new(),
        }
    }

    fn run(world: &mut World, seconds: f32) {
        for _ in 0..(seconds * 30.0) as u32 {
            world.update(1.0 / 30.0, &mut |_| 0);
        }
    }

    #[test]
    fn programs_map_to_the_promised_species() {
        assert_eq!(
            species_for(Category::Browser, "chrome.exe", 300.0),
            SpeciesId::Whale
        );
        assert_eq!(
            species_for(Category::Security, "MsMpEng.exe", 300.0),
            SpeciesId::Shark
        );
        assert_eq!(
            species_for(Category::SystemHost, "svchost.exe", 20.0),
            SpeciesId::Sardine
        );
        // Çok bellek kullanan sıradan bir program da balinadır; sistem ve güvenlik süreçleri değil.
        assert_eq!(
            species_for(Category::Dev, "code.exe", 3000.0),
            SpeciesId::Whale
        );
        assert_eq!(
            species_for(Category::Dev, "code.exe", 500.0),
            SpeciesId::Bonito
        );
        assert_eq!(
            species_for(Category::Security, "MsMpEng.exe", 3000.0),
            SpeciesId::Shark
        );
        assert_eq!(
            species_for(Category::Core, "Memory Compression", 3000.0),
            SpeciesId::Grouper
        );
    }

    #[test]
    fn memory_sets_size_and_cpu_sets_speed() {
        let sp = species(SpeciesId::Bream);
        let sizes: Vec<f32> = [20.0, 100.0, 400.0, 1500.0]
            .iter()
            .map(|m| target_len(&sp, *m))
            .collect();
        assert!(
            sizes.windows(2).all(|w| w[1] > w[0]),
            "bellek arttıkça boy büyümeli: {sizes:?}"
        );
        assert!(
            (target_len(&sp, BASE_MB) - sp.beh.base_len).abs() < 1e-4,
            "50 MB = türün temel boyu"
        );
        assert!(activity_for(0.0) < 0.01 && activity_for(5.0) > 0.3 && activity_for(50.0) > 0.95);

        // Aynı türden iki balık: işlemciyi kullanan belirgin biçimde hızlı yüzer.
        let mut world = World::new(3, 16.0 / 9.0, Vec::new(), Vec3::new(4.4, -4.0, -3.4));
        world.apply_snapshot(snapshot(vec![
            entry("tembel", Category::Office, 100.0, 0.0),
            entry("caliskan", Category::Office, 100.0, 40.0),
        ]));
        let (mut slow, mut fast) = (0.0, 0.0);
        for _ in 0..900 {
            world.update(1.0 / 30.0, &mut |_| 0);
            slow += world
                .fish
                .iter()
                .find(|f| f.info.key == "tembel")
                .unwrap()
                .speed;
            fast += world
                .fish
                .iter()
                .find(|f| f.info.key == "caliskan")
                .unwrap()
                .speed;
        }
        assert!(
            fast > slow * 2.0,
            "ortalama hız: boşta {:.2}, yüklü {:.2}",
            slow / 900.0,
            fast / 900.0
        );
    }

    #[test]
    fn fish_stay_inside_the_tank_and_never_loop() {
        let scenery = crate::scene::env::build(7);
        let mut world = World::new(11, 16.0 / 9.0, scenery.obstacles.clone(), scenery.anemone);
        let mut demo = Demo::new(11);
        let mut worst = (0.0f32, String::new());
        for step in 0..(150 * 30) {
            if step % 45 == 0 {
                world.apply_snapshot(demo.step(1.5));
            }
            world.update(1.0 / 30.0, &mut |_| 0);
            if step < 20 * 30 {
                continue;
            }
            for f in world.fish.iter().filter(|f| f.state == State::Roaming) {
                assert!(
                    f.pos.is_finite() && f.fwd.is_finite() && f.speed.is_finite(),
                    "{}: sayı bozuldu",
                    f.info.key
                );
                // Dikine takla yok: balık hiçbir zaman dimdik yukarı ya da aşağı bakmaz.
                assert!(f.fwd.y.abs() < 0.75, "{} dikleşti: {:?}", f.info.key, f.fwd);
                assert!(
                    f.pos.y < SURFACE_Y + 0.2,
                    "{} sudan çıktı: {:?}",
                    f.info.key,
                    f.pos
                );
                assert!(
                    f.pos.y > floor_height(f.pos.x, f.pos.z) - 0.5,
                    "{} kuma gömüldü: {:?}",
                    f.info.key,
                    f.pos
                );
                let (hw, _) = world.view.half_extent(f.pos.z);
                let out = f.pos.x.abs() - hw;
                if out > worst.0 {
                    worst = (out, f.info.key.clone());
                }
            }
        }
        // Gövdenin ortası görüş alanının kenarından en çok birkaç birim taşabilir (ağır dönen balina).
        assert!(
            worst.0 < 4.0,
            "{} görüş alanından {:.1} birim taştı",
            worst.1,
            worst.0
        );
    }

    #[test]
    fn big_fish_glide_instead_of_twitching() {
        // Balina hedefini ikide bir değiştirmemeli, sağa-sola titrememeli; dönüşü yumuşak olmalı.
        #[derive(Default)]
        struct Track {
            last_step: u32,
            goal: Option<Vec3>,
            yaw: Option<f32>,
            rate: Option<f32>,
            sign: f32,
            steps: u32,
            goals: u32,
            reversals: u32,
            jump: f32,
        }
        let scenery = crate::scene::env::build(7);
        let mut world = World::new(11, 16.0 / 9.0, scenery.obstacles.clone(), scenery.anemone);
        let mut demo = Demo::new(11);
        let mut tracks: std::collections::HashMap<String, Track> = std::collections::HashMap::new();
        let dt = 1.0 / 30.0;
        for step in 0..(140 * 30) {
            if step % 45 == 0 {
                world.apply_snapshot(demo.step(1.5));
            }
            world.update(dt, &mut |_| 0);
            if step < 20 * 30 {
                continue;
            }
            for f in world
                .fish
                .iter()
                .filter(|f| f.state == State::Roaming && !f.school && f.len > 4.0)
            {
                let t = tracks.entry(f.info.key.clone()).or_default();
                if t.last_step + 1 != step {
                    // İzleme kesildi (balık küçüldü ya da yeni geldi): baştan başla.
                    (t.goal, t.yaw, t.rate, t.sign) = (None, None, None, 0.0);
                }
                t.last_step = step;
                t.steps += 1;
                if t.goal.map(|g| g.distance(f.goal) > 0.5).unwrap_or(false) {
                    t.goals += 1;
                }
                t.goal = Some(f.goal);
                let yaw = f.fwd.z.atan2(f.fwd.x);
                if let Some(prev) = t.yaw {
                    let rate = wrap_angle(yaw - prev) / dt;
                    if let Some(before) = t.rate {
                        t.jump = t.jump.max((rate - before).abs() / dt);
                    }
                    if rate.abs() > 0.03 {
                        if t.sign != 0.0 && rate.signum() != t.sign {
                            t.reversals += 1;
                        }
                        t.sign = rate.signum();
                    }
                    t.rate = Some(rate);
                }
                t.yaw = Some(yaw);
            }
        }
        let mut checked = 0;
        for (key, t) in &tracks {
            let minutes = t.steps as f32 / 30.0 / 60.0;
            if minutes < 0.5 {
                continue;
            }
            checked += 1;
            assert!(
                (t.goals as f32) < 25.0 * minutes,
                "{key}: {:.1} dakikada {} kez hedef değiştirdi",
                minutes,
                t.goals
            );
            assert!(
                (t.reversals as f32) < 30.0 * minutes,
                "{key}: {:.1} dakikada {} kez dönüş yönü değiştirdi",
                minutes,
                t.reversals
            );
            assert!(
                t.jump < 8.0,
                "{key}: dönüş hızı bir karede {:.1} rad/sn² sıçradı",
                t.jump
            );
        }
        assert!(checked >= 2, "sınanacak büyük balık çıkmadı ({checked})");
    }

    #[test]
    fn opened_programs_swim_in_and_closed_ones_swim_away() {
        let mut world = World::new(5, 16.0 / 9.0, Vec::new(), Vec3::new(4.4, -4.0, -3.4));
        world.apply_snapshot(snapshot(vec![entry("eski", Category::Office, 75.0, 1.0)]));
        run(&mut world, 2.0);
        // İlk görüntüdeki programlar doğrudan akvaryumdadır.
        assert_eq!(world.fish.len(), 1);
        assert_eq!(world.fish[0].state, State::Roaming);

        // Yeni açılan program kenardan girer.
        world.apply_snapshot(snapshot(vec![
            entry("eski", Category::Office, 75.0, 1.0),
            entry("yeni", Category::Media, 40.0, 5.0),
        ]));
        let newcomer = world
            .fish
            .iter()
            .find(|f| f.info.key == "yeni")
            .expect("yeni balık yok");
        assert_eq!(newcomer.state, State::Entering);
        let (hw, _) = world.view.half_extent(newcomer.pos.z);
        assert!(
            newcomer.pos.x.abs() > hw,
            "yeni balık görüş alanının dışından başlamalı"
        );
        run(&mut world, 14.0);
        assert_eq!(
            world
                .fish
                .iter()
                .find(|f| f.info.key == "yeni")
                .unwrap()
                .state,
            State::Roaming
        );

        // Kapanan program yüzüp gider ve sonunda akvaryumdan çıkar.
        world.apply_snapshot(snapshot(vec![entry("yeni", Category::Media, 40.0, 5.0)]));
        assert_eq!(
            world
                .fish
                .iter()
                .find(|f| f.info.key == "eski")
                .unwrap()
                .state,
            State::Leaving
        );
        run(&mut world, 40.0);
        assert!(
            world.fish.iter().all(|f| f.info.key != "eski"),
            "kapanan programın balığı hâlâ burada"
        );
        assert_eq!(world.fish.len(), 1);
    }

    #[test]
    fn a_program_that_outgrows_the_limit_turns_into_a_whale_and_back() {
        let mut world = World::new(5, 16.0 / 9.0, Vec::new(), Vec3::new(4.4, -4.0, -3.4));
        let snap = |mem: f32| {
            snapshot(vec![
                entry("derleyici", Category::Dev, mem, 1.0),
                entry("tarayici", Category::Browser, 300.0, 1.0),
                entry("koruyucu", Category::Security, mem, 1.0),
            ])
        };
        let fish = |w: &World, key: &str| {
            w.fish
                .iter()
                .find(|f| f.info.key == key)
                .map(|f| (f.species, f.len))
                .unwrap()
        };
        let swim = |w: &mut World, ticks: u32| {
            for _ in 0..ticks {
                w.update(1.0 / 30.0, &mut |_| 0);
            }
        };
        world.apply_snapshot(snap(900.0));
        swim(&mut world, 60);
        let (species, before) = fish(&world, "derleyici");
        assert_eq!(species, SpeciesId::Bonito);
        assert!(world.evolved.is_empty());

        // Eşiği aşınca olduğu yerde balinaya dönüşür: boy sıçramaz, kabarcık çıkar, sonra büyür.
        let bubbles = world.bubbles.len();
        world.apply_snapshot(snap(2100.0));
        let (species, len) = fish(&world, "derleyici");
        assert_eq!(species, SpeciesId::Whale);
        assert!(
            (len - before).abs() < 0.05,
            "boy sıçradı: {before} -> {len}"
        );
        assert!(
            world.bubbles.len() >= bubbles + 14,
            "dönüşümde kabarcık çıkmadı"
        );
        assert_eq!(
            world.evolved,
            vec![("derleyici".to_string(), SpeciesId::Whale)]
        );
        swim(&mut world, 240);
        assert!(
            fish(&world, "derleyici").1 > before * 1.6,
            "balina büyümedi"
        );
        // Türü belleğe bağlı olmayanlar olduğu gibi kalır.
        assert_eq!(fish(&world, "koruyucu").0, SpeciesId::Shark);
        assert_eq!(fish(&world, "tarayici").0, SpeciesId::Whale);

        // Eşiğin biraz altında hâlâ balinadır: gidip gelmez.
        world.evolved.clear();
        world.apply_snapshot(snap(1800.0));
        assert_eq!(fish(&world, "derleyici").0, SpeciesId::Whale);
        assert!(world.evolved.is_empty());

        // Yeterince küçülünce eski türüne döner ve o türün boyuna iner.
        world.apply_snapshot(snap(1500.0));
        let (species, len) = fish(&world, "derleyici");
        assert_eq!(species, SpeciesId::Bonito);
        let bonito = super::species(SpeciesId::Bonito).beh;
        assert!(
            len <= bonito.base_len * bonito.max_scale + 1e-3,
            "palamut balina boyunda kaldı: {len}"
        );
        assert_eq!(
            world.evolved,
            vec![("derleyici".to_string(), SpeciesId::Bonito)]
        );
        assert_eq!(fish(&world, "tarayici").0, SpeciesId::Whale);
    }

    #[test]
    fn fish_bodies_do_not_overlap() {
        let mut world = World::new(5, 16.0 / 9.0, Vec::new(), Vec3::new(4.4, -4.0, -3.4));
        world.apply_snapshot(snapshot(
            (0..12)
                .map(|i| entry(&format!("p{i}"), Category::Other, 400.0, 5.0))
                .collect(),
        ));
        run(&mut world, 20.0);
        let mut worst = 0.0f32;
        for (i, a) in world.fish.iter().enumerate() {
            for b in &world.fish[i + 1..] {
                let (ha, hb) = (a.fwd * a.len * 0.4, b.fwd * b.len * 0.4);
                let (pa, pb) = closest_points(a.pos - ha, a.pos + ha, b.pos - hb, b.pos + hb);
                worst = worst.max((a.len + b.len) * 0.13 - pa.distance(pb));
            }
        }
        assert!(worst < 0.05, "fish overlap by {worst}");
    }

    #[test]
    fn connections_become_flag_bubbles() {
        let mut world = World::new(9, 16.0 / 9.0, Vec::new(), Vec3::new(4.4, -4.0, -3.4));
        let mut e = entry("tarayici", Category::Browser, 450.0, 2.0);
        e.conns = 3;
        e.countries = vec![(crate::sys::cc("TR"), 2), (crate::sys::cc("DE"), 1)];
        world.apply_snapshot(snapshot(vec![e.clone()]));
        // Yeni açılan bağlantı hemen bir baloncuk çıkarır; hücre numarası bayrak atlasından gelir.
        e.fresh = vec![crate::sys::cc("DE")];
        world.apply_snapshot(snapshot(vec![e]));
        let mut asked = Vec::new();
        let mut seen = false;
        for _ in 0..900 {
            world.update(1.0 / 30.0, &mut |code| {
                asked.push(code);
                42
            });
            seen |= world
                .bubbles
                .iter()
                .any(|b| b.kind == BubbleKind::Flag && b.cell == 42);
        }
        assert!(
            asked.contains(&crate::sys::cc("DE")) && asked.contains(&crate::sys::cc("TR")),
            "sorulan ülkeler: {asked:?}"
        );
        assert!(seen, "bayraklı baloncuk hiç görünmedi");
        // Baloncuklar yükselir ve yüzeyde patlar: sonsuza dek birikmezler.
        for _ in 0..3000 {
            world.update(1.0 / 30.0, &mut |_| 42);
        }
        // Disk depth keeps idle fish deeper, so bubbles rise longer: steady state ~40-46 (was <40),
        // stable over 12000 ticks. 80 still catches real accumulation (MAX_BUBBLES is 420).
        assert!(
            world.bubbles.len() < 80,
            "baloncuklar birikiyor: {}",
            world.bubbles.len()
        );
        assert!(world.bubbles.iter().all(|b| b.pos.y <= SURFACE_Y + 0.1));
    }

    #[test]
    fn pick_hits_the_fish_under_the_cursor_and_misses_empty_water() {
        let mut world = World::new(5, 16.0 / 9.0, Vec::new(), Vec3::new(4.4, -4.0, -3.4));
        world.apply_snapshot(snapshot(vec![entry(
            "chrome",
            Category::Browser,
            400.0,
            1.0,
        )]));
        let (w, h) = (1280.0, 720.0);
        let cam = crate::scene::Camera::new(w / h, 0.0);
        let f = &world.fish[0];
        let (c, _) = cam.project(f.pos, w, h).expect("on screen");
        assert_eq!(world.pick(&cam, c.x, c.y, w, h), Some(f.id));
        assert_eq!(world.pick(&cam, 2.0, 2.0, w, h), None);
    }
}
