//! Bilgi katmanı: sistem özeti, balık bilgi kartı, ad etiketleri ve bildirimler.

use crate::fish::species::SpeciesId;
use crate::flags::FlagAtlas;
use crate::gfx::ui::{rgba, Color, Painter};
use crate::lang::{self, country_name, Lang, Msg};
use crate::scene::Camera;
use crate::sim::{Fish, State, World};
use crate::sys::{Category, HostStatus, Snapshot};
use glam::Vec3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Labels {
    Off,
    /// Yalnızca en büyük balıklar.
    Big,
    /// Yalnızca çalışan servisler (Docker, Ollama, veritabanları vb.).
    Services,
    All,
}

pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    pub age: f32,
}

/// Bildirimin konusu; solundaki işareti belirler.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    /// Program açıldı.
    Joined,
    /// Program kapandı.
    Left,
    /// Program büyüyüp balinaya dönüştü.
    Grew,
}

const TOAST_LIFE: f32 = 5.5;

/// Paneldeki bayrak satırında imlecin üstünde durduğu şey.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlagHover {
    /// Bir ülkenin bayrağı.
    Country(u16),
    /// Satıra sığmayan ülkeleri gösteren "+N".
    More,
}

/// Bayrak satırındaki bir öğe: bayrak ve sayısı, ya da sığmayanlar için "+N".
struct FlagItem {
    x: f32,
    w: f32,
    kind: FlagHover,
    count: u32,
}

/// Bütün programların bağlantıları ülkelere göre toplanır (çoktan aza).
pub fn country_totals(snap: &Snapshot) -> Vec<(u16, u32)> {
    let mut totals: Vec<(u16, u32)> = Vec::new();
    for e in &snap.entries {
        for (code, n) in &e.countries {
            match totals.iter_mut().find(|t| t.0 == *code) {
                Some(t) => t.1 += n,
                None => totals.push((*code, *n)),
            }
        }
    }
    totals.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    totals
}

/// Verilen ülkeye bağlı programlar ve bağlantı sayıları (çoktan aza).
pub fn programs_for(snap: &Snapshot, code: u16) -> Vec<(String, u32)> {
    let mut list: Vec<(String, u32)> = Vec::new();
    for e in &snap.entries {
        let Some((_, n)) = e.countries.iter().find(|c| c.0 == code) else {
            continue;
        };
        // Hizmet barındırıcıları hizmetin adıyla anılır; adı bilinmeyenler tek satırda toplanır.
        let name = if e.category == Category::SystemHost {
            if e.detail.is_empty() {
                "svchost".to_string()
            } else {
                format!("svchost · {}", e.detail)
            }
        } else {
            e.title().to_string()
        };
        match list.iter_mut().find(|x| x.0 == name) {
            Some(x) => x.1 += n,
            None => list.push((name, *n)),
        }
    }
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

pub struct Hud {
    /// Metinlerin yazıldığı dil (her güncellemede geçerli dilden alınır).
    pub lang: Lang,
    pub labels: Labels,
    pub panel: bool,
    /// Show the remote hosts' rows inside the panel (off = only this machine).
    pub table: bool,
    /// Yardım satırının ekranda kalacağı süre (sn).
    pub help: f32,
    pub toasts: Vec<Toast>,
    /// Kısa süreli bilgi iletisi (tuşla yapılan değişiklikler).
    pub notice: Option<(String, f32)>,
    /// Panelin son çizildiği yer (x, y, genişlik, yükseklik); panel gizliyse yok.
    pub panel_rect: Option<[f32; 4]>,
    /// İmleç paneldeki bir bayrağın üstündeyse hangisi.
    pub flag_hover: Option<FlagHover>,
    /// Bayrak kartının son çizildiği yer; etiketler bunun altına yazılmaz.
    card_rect: Option<[f32; 4]>,
}

/// Bir karenin çizimi için gerekenler.
pub struct View<'a> {
    pub world: &'a World,
    pub cam: &'a Camera,
    pub w: f32,
    pub h: f32,
    /// Panelin, bildirimlerin ve yardım satırının yerleştiği alan: [sol, üst, sağ, alt].
    /// Olağan durumda pencerenin tamamıdır; birden çok ekrana yayılmış akvaryumda ana ekrandır.
    pub area: [f32; 4],
    pub scale: f32,
    pub cursor: Option<(f32, f32)>,
    pub hour: f32,
    /// Günün saati elle seçildiyse adı ("Gece" gibi); otomatikse boş.
    pub tod: &'a str,
    pub demo: bool,
    pub wallpaper: bool,
    /// Hovered disk rock: (title, growth line).
    pub rock_tip: Option<(&'a str, Option<&'a str>)>,
}

const WHITE: u32 = 0xF2FAFF;
const DIM: u32 = 0xA9C9DC;
const ACCENT: u32 = 0x62D5FF;
const WARM: u32 = 0xFFB65C;
const GREEN: u32 = 0x7BE495;
const RED: u32 = 0xFF8170;

/// Gövdenin karın altına uzaklığı (boy biriminde): etiket bunun hemen altına yazılır.
fn belly(id: SpeciesId) -> f32 {
    match id {
        SpeciesId::Sardine => 0.12,
        SpeciesId::Bream => 0.24,
        SpeciesId::Clown => 0.22,
        SpeciesId::BlueTang => 0.27,
        SpeciesId::YellowTang => 0.32,
        SpeciesId::Idol => 0.42,
        SpeciesId::Bonito => 0.16,
        SpeciesId::Grouper => 0.2,
        SpeciesId::Shark => 0.14,
        SpeciesId::Whale => 0.14,
        SpeciesId::Manta => 0.08,
    }
}

fn card(p: &mut Painter, x: f32, y: f32, w: f32, h: f32, s: f32) {
    p.rect(
        x - 1.0,
        y - 1.0,
        w + 2.0,
        h + 2.0,
        13.0 * s,
        rgba(0x9FDCFF, 0.2),
    );
    p.rect(x, y, w, h, 12.0 * s, rgba(0x05121F, 0.9));
}

fn bar(p: &mut Painter, x: f32, y: f32, w: f32, h: f32, frac: f32, color: Color) {
    p.rect(x, y, w, h, h * 0.5, rgba(0xFFFFFF, 0.13));
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        p.rect(x, y, (w * f).max(h), h, h * 0.5, color);
    }
}

/// Yükün rengi: sakinken mavi, yoğunken turuncu-kırmızı.
/// Load-average bar colour (load1 / ncpu): normal below 0.7, warm up to 1.0, red above.
fn loadavg_color(frac: f32) -> Color {
    if frac > 1.0 {
        rgba(RED, 0.95)
    } else if frac >= 0.7 {
        rgba(WARM, 0.95)
    } else {
        rgba(ACCENT, 0.95)
    }
}

fn load_color(frac: f32) -> Color {
    if frac > 0.85 {
        rgba(RED, 0.95)
    } else if frac > 0.6 {
        rgba(WARM, 0.95)
    } else {
        rgba(ACCENT, 0.95)
    }
}

impl Hud {
    pub fn new() -> Hud {
        Hud {
            lang: lang::current(),
            labels: Labels::Big,
            panel: true,
            table: true,
            help: 14.0,
            toasts: Vec::new(),
            notice: None,
            panel_rect: None,
            flag_hover: None,
            card_rect: None,
        }
    }

    /// Metnin panelin dilindeki karşılığı.
    pub fn t(&self, msg: Msg) -> &'static str {
        lang::in_lang(msg, self.lang)
    }

    pub fn num(&self, x: f32, decimals: usize) -> String {
        lang::number(self.lang, x, decimals)
    }

    /// (text, bar fraction, bar colour): "load 1.23" (1-min load; bar = load1 / ncpu) when the
    /// host has a load average, otherwise the CPU percentage.
    fn cpu_or_load(&self, load: Option<[f32; 3]>, ncpu: u32, cpu: f32) -> (String, f32, Color) {
        match load {
            Some([l1, _, _]) => {
                let f = (l1 / ncpu.max(1) as f32).clamp(0.0, 1.0);
                let raw = l1 / ncpu.max(1) as f32;
                (format!("{}", self.num(l1, 2)), f, loadavg_color(raw))
            }
            None => (self.pct(cpu), cpu / 100.0, load_color(cpu / 100.0)),
        }
    }

    pub fn pct(&self, x: f32) -> String {
        lang::percent(self.lang, x)
    }

    pub fn mem(&self, mb: f32) -> String {
        if mb >= 1024.0 {
            format!("{} {}", self.num(mb / 1024.0, 2), self.t(Msg::UnitGb))
        } else {
            format!("{} {}", self.num(mb, 0), self.t(Msg::UnitMb))
        }
    }

    pub fn say(&mut self, text: String) {
        self.notice = Some((text, 2.6));
    }

    pub fn toast(&mut self, text: String, kind: ToastKind) {
        self.toasts.push(Toast {
            text,
            kind,
            age: 0.0,
        });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    pub fn cycle_labels(&mut self) {
        self.labels = match self.labels {
            Labels::Big => Labels::Services,
            Labels::Services => Labels::All,
            Labels::All => Labels::Off,
            Labels::Off => Labels::Big,
        };
        let text = match self.labels {
            Labels::Big => self.t(Msg::LabelsBig),
            Labels::Services => self.t(Msg::LabelsServices),
            Labels::All => self.t(Msg::LabelsAll),
            Labels::Off => self.t(Msg::LabelsOff),
        };
        self.say(text.to_string());
    }

    pub fn update(&mut self, dt: f32) {
        // Dil çalışırken değişebilir (simge menüsü ya da G tuşu).
        self.lang = lang::current();
        self.help = (self.help - dt).max(0.0);
        for t in &mut self.toasts {
            t.age += dt;
        }
        self.toasts.retain(|t| t.age < TOAST_LIFE);
        let expired = match &mut self.notice {
            Some((_, left)) => {
                *left -= dt;
                *left <= 0.0
            }
            None => false,
        };
        if expired {
            self.notice = None;
        }
    }

    pub fn draw(&mut self, p: &mut Painter, flags: &mut FlagAtlas, v: &View) {
        if !p.has_font() {
            return;
        }
        self.draw_labels(p, v);
        if self.panel {
            self.draw_panel(p, flags, v);
        } else {
            self.panel_rect = None;
            self.flag_hover = None;
            self.card_rect = None;
        }
        self.draw_toasts(p, v);
        self.draw_help(p, v);
        self.draw_notice(p, v);
        self.draw_tooltip(p, flags, v);
        self.draw_rock_tip(p, v);
    }

    fn draw_rock_tip(&self, p: &mut Painter, v: &View) {
        let Some((title, growth)) = v.rock_tip else {
            return;
        };
        let s = v.scale;
        let (big, small) = (15.0 * s, 12.5 * s);
        let pad = 12.0 * s;
        let mut width = p.measure(big, true, title);
        if let Some(g) = growth {
            width = width.max(p.measure(small, false, g));
        }
        width += pad * 2.0;
        let height = pad * 2.0 - 4.0 * s
            + p.line_height(big)
            + growth.map_or(0.0, |_| p.line_height(small) + 2.0 * s);
        let anchor = v.cursor.unwrap_or((v.w * 0.5, v.h * 0.5));
        let (mut x, mut y) = (anchor.0 + 20.0 * s, anchor.1 + 22.0 * s);
        if x + width > v.w - 8.0 {
            x = anchor.0 - width - 20.0 * s;
        }
        if y + height > v.h - 8.0 {
            y = anchor.1 - height - 16.0 * s;
        }
        let (x, y) = (x.max(8.0), y.max(8.0));
        card(p, x, y, width, height, s);
        let mut cy = y + pad - 3.0 * s;
        p.text(x + pad, cy, big, true, rgba(WHITE, 1.0), title);
        cy += p.line_height(big) + 2.0 * s;
        if let Some(g) = growth {
            p.text(x + pad, cy, small, false, rgba(WARM, 0.98), g);
        }
    }

    fn title_of(f: &Fish) -> &str {
        f.info.title()
    }

    /// İmleç panelin üstünde mi? (Öyleyse arkasındaki balık seçilmez, tıklama yem atmaz.)
    pub fn over_panel(&self, cursor: Option<(f32, f32)>) -> bool {
        match (self.panel_rect, cursor) {
            (Some(r), Some((x, y))) if self.panel => {
                x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
            }
            _ => false,
        }
    }

    /// Metni verilen genişliğe sığdırır; sığmazsa sonunu "…" ile keser.
    fn fit(p: &mut Painter, px: f32, text: &str, max_w: f32) -> String {
        if p.measure(px, false, text) <= max_w {
            return text.to_string();
        }
        let mut chars: Vec<char> = text.chars().collect();
        while chars.len() > 1 {
            chars.pop();
            let cut: String = chars.iter().collect::<String>() + "…";
            if p.measure(px, false, &cut) <= max_w {
                return cut;
            }
        }
        "…".to_string()
    }

    fn draw_labels(&self, p: &mut Painter, v: &View) {
        // İmleç paneldeki bir bayrağın üstündeyken yalnızca o ülkeye bağlı balıklar etiketlenir
        // (sürü üyeleri de, etiketler kapalı olsa da): "kim bağlı?" sorusunun yanıtı sahnede görünür.
        let country = match self.flag_hover {
            Some(FlagHover::Country(c)) => Some(c),
            _ => None,
        };
        if self.labels == Labels::Off && country.is_none() {
            return;
        }
        let connected = |f: &Fish| {
            country
                .map(|c| f.info.countries.iter().any(|x| x.0 == c))
                .unwrap_or(false)
        };
        let mut list: Vec<&Fish> = v
            .world
            .fish
            .iter()
            .filter(|f| {
                f.state != State::Leaving
                    && if country.is_some() {
                        connected(f)
                    } else if self.labels == Labels::Services {
                        f.info.is_service() || f.info.is_high_resource()
                    } else {
                        !f.school
                    }
            })
            .collect();
        list.sort_by(|a, b| b.len.total_cmp(&a.len));
        let n = if self.labels == Labels::Big && country.is_none() {
            12
        } else {
            list.len()
        };
        let px = 12.5 * v.scale;
        let line = p.line_height(px);
        let panel_left = v.area[2] - self.panel_width(p, v) - 28.0 * v.scale;
        // Yerleşen etiketlerin kutuları: sonraki (daha küçük balığın) etiketi bunlara binmez.
        // Açık duran bayrak kartı da dolu sayılır; etiketler onun altına yazılmaz.
        let mut placed: Vec<[f32; 4]> = self.card_rect.into_iter().collect();
        for f in list.iter().take(n) {
            if Some(f.id) == v.world.hovered {
                continue;
            }
            let Some((sp, depth)) =
                v.cam
                    .project(f.pos - Vec3::Y * (f.len * belly(f.species) + 0.1), v.w, v.h)
            else {
                continue;
            };
            if sp.x < 20.0 || sp.x > v.w - 20.0 || sp.y < 10.0 || sp.y > v.h - 24.0 {
                continue;
            }
            let text = Self::title_of(f);
            let tw = p.measure(px, false, text);
            let x = (sp.x - tw * 0.5).clamp(6.0, (v.w - tw - 6.0).max(6.0));
            // Sistem panelinin üstüne yazma.
            if self.panel
                && x + tw > panel_left
                && x < v.area[2]
                && sp.y > v.area[1] - line
                && sp.y
                    < v.area[1]
                        + (196.0 * v.scale).max(
                            self.panel_rect
                                .map_or(0.0, |r| r[1] + r[3] - v.area[1] + 8.0),
                        )
            {
                continue;
            }
            let clear = |y: f32, placed: &[[f32; 4]]| {
                placed.iter().all(|r| {
                    x + tw + 6.0 < r[0]
                        || x > r[0] + r[2] + 6.0
                        || y + line < r[1]
                        || y > r[1] + r[3]
                })
            };
            // Önce balığın hemen altı; doluysa bir satır aşağısı; o da doluysa etiket yazılmaz.
            let Some(y) = [sp.y, sp.y + line].into_iter().find(|y| clear(*y, &placed)) else {
                continue;
            };
            placed.push([x, y, tw, line]);
            let alpha = if country.is_some() {
                0.98
            } else {
                (1.2 - depth / 34.0).clamp(0.42, 0.92) * (f.age / 1.5).min(1.0)
            };
            p.text_shadow(x, y, px, country.is_some(), rgba(0xEAF6FF, alpha), text);
        }
    }

    /// Bayrak satırının yerleşimi: hangi öğe nerede duracak. Sığmayan ülkeler "+N" olur.
    #[allow(clippy::too_many_arguments)]
    fn flag_layout(
        &self,
        p: &mut Painter,
        x: f32,
        size: f32,
        countries: &[(u16, u32)],
        max: usize,
        max_w: f32,
        s: f32,
    ) -> Vec<FlagItem> {
        let px = 12.0 * s;
        let mut items = Vec::new();
        let mut cx = x;
        for (i, (code, n)) in countries.iter().enumerate() {
            let label_w = p.measure(px, true, &n.to_string());
            let need = size + 4.0 * s + label_w + 9.0 * s;
            if i >= max || cx + need - x > max_w {
                let more = (countries.len() - i) as u32;
                let w = p.measure(px, false, &format!("+{more}"));
                items.push(FlagItem {
                    x: cx,
                    w,
                    kind: FlagHover::More,
                    count: more,
                });
                break;
            }
            items.push(FlagItem {
                x: cx,
                w: size + 4.0 * s + label_w,
                kind: FlagHover::Country(*code),
                count: *n,
            });
            cx += need;
        }
        items
    }

    /// Bayrak satırını çizer; `hover` ile verilen öğe vurgulanır.
    #[allow(clippy::too_many_arguments)]
    fn flag_draw(
        &self,
        p: &mut Painter,
        flags: &mut FlagAtlas,
        items: &[FlagItem],
        y: f32,
        size: f32,
        s: f32,
        hover: Option<FlagHover>,
    ) {
        let px = 12.0 * s;
        let ty = y + (size - p.line_height(px)) * 0.5;
        for it in items {
            let hot = hover == Some(it.kind);
            match it.kind {
                FlagHover::More => {
                    p.text(
                        it.x,
                        ty,
                        px,
                        hot,
                        rgba(if hot { WHITE } else { DIM }, 0.95),
                        &format!("+{}", it.count),
                    );
                }
                FlagHover::Country(code) => {
                    let cell = flags.cell(code);
                    let ring = if hot { 2.5 * s } else { 1.0 };
                    p.rect(
                        it.x - ring,
                        y - ring,
                        size + ring * 2.0,
                        size + ring * 2.0,
                        size,
                        if hot {
                            rgba(ACCENT, 0.98)
                        } else {
                            rgba(0xFFFFFF, 0.28)
                        },
                    );
                    p.image(
                        it.x,
                        y,
                        size,
                        size,
                        FlagAtlas::uv(cell),
                        [1.0, 1.0, 1.0, 1.0],
                        true,
                    );
                    p.text(
                        it.x + size + 4.0 * s,
                        ty,
                        px,
                        true,
                        rgba(WHITE, 0.95),
                        &it.count.to_string(),
                    );
                }
            }
        }
    }

    /// Bir ülkenin kartı: o ülkeye bağlı programlar ve bağlantı sayıları.
    #[allow(clippy::too_many_arguments)]
    fn draw_country_card(
        &self,
        p: &mut Painter,
        flags: &mut FlagAtlas,
        v: &View,
        right: f32,
        top: f32,
        min_w: f32,
        code: u16,
    ) -> [f32; 4] {
        let s = v.scale;
        let list = programs_for(&v.world.snapshot, code);
        let total: u32 = list.iter().map(|x| x.1).sum();
        let (pad, small, big, tiny) = (14.0 * s, 12.5 * s, 14.5 * s, 11.0 * s);
        let row = p.line_height(small) + 3.0 * s;
        let head = 26.0 * s;
        let name = country_name(code, self.lang);
        let count_text = lang::fill(self.t(Msg::ConnectionCount), &[&total.to_string()]);
        let rows = list.len().min(9);
        let extra = list.len() - rows;
        let hint = self.t(Msg::LabelledHint);

        let mut inner = head
            + 8.0 * s
            + p.measure(big, true, &name)
            + 16.0 * s
            + p.measure(small, false, &count_text);
        for (n, c) in list.iter().take(rows) {
            inner = inner.max(
                p.measure(small, false, n) + 18.0 * s + p.measure(small, true, &c.to_string()),
            );
        }
        inner = inner.max(p.measure(tiny, false, hint));
        let w = (inner + pad * 2.0).clamp(min_w, (420.0 * s).max(min_w));
        let h = pad
            + head
            + 10.0 * s
            + rows as f32 * row
            + if extra > 0 { row } else { 0.0 }
            + 5.0 * s
            + p.line_height(tiny)
            + pad
            - 4.0 * s;
        let x = (right - w).max(v.area[0] + 8.0);
        let y = top.min(v.area[3] - h - 8.0).max(v.area[1] + 8.0);
        card(p, x, y, w, h, s);

        let cell = flags.cell(code);
        p.rect(
            x + pad - 1.0,
            y + pad - 1.0,
            head + 2.0,
            head + 2.0,
            head,
            rgba(0xFFFFFF, 0.28),
        );
        p.image(
            x + pad,
            y + pad,
            head,
            head,
            FlagAtlas::uv(cell),
            [1.0, 1.0, 1.0, 1.0],
            true,
        );
        let title_w =
            w - pad * 2.0 - head - 8.0 * s - 16.0 * s - p.measure(small, false, &count_text);
        let shown_name = Self::fit(p, big, &name, title_w.max(20.0));
        p.text(
            x + pad + head + 8.0 * s,
            y + pad + (head - p.line_height(big)) * 0.5,
            big,
            true,
            rgba(WHITE, 1.0),
            &shown_name,
        );
        let cw = p.measure(small, false, &count_text);
        p.text(
            x + w - pad - cw,
            y + pad + (head - p.line_height(small)) * 0.5,
            small,
            false,
            rgba(DIM, 0.95),
            &count_text,
        );

        let mut cy = y + pad + head + 10.0 * s;
        p.rect(
            x + pad,
            cy - 5.0 * s,
            w - pad * 2.0,
            1.0,
            0.0,
            rgba(0xFFFFFF, 0.14),
        );
        for (n, c) in list.iter().take(rows) {
            let value = c.to_string();
            let vw = p.measure(small, true, &value);
            let text = Self::fit(p, small, n, w - pad * 2.0 - vw - 14.0 * s);
            p.text(x + pad, cy, small, false, rgba(WHITE, 0.95), &text);
            p.text(x + w - pad - vw, cy, small, true, rgba(WHITE, 0.98), &value);
            cy += row;
        }
        if extra > 0 {
            let more = lang::fill(self.t(Msg::MorePrograms), &[&extra.to_string()]);
            p.text(x + pad, cy, small, false, rgba(DIM, 0.9), &more);
            cy += row;
        }
        p.text(x + pad, cy + 5.0 * s, tiny, false, rgba(DIM, 0.85), hint);
        [x, y, w, h]
    }

    /// "+N" kartı: satıra sığmayan ülkeler.
    #[allow(clippy::too_many_arguments)]
    fn draw_more_card(
        &self,
        p: &mut Painter,
        flags: &mut FlagAtlas,
        v: &View,
        right: f32,
        top: f32,
        min_w: f32,
        rest: &[(u16, u32)],
    ) -> [f32; 4] {
        let s = v.scale;
        let (pad, small, big) = (14.0 * s, 12.5 * s, 14.5 * s);
        let size = 18.0 * s;
        let row = size.max(p.line_height(small)) + 5.0 * s;
        let rows = rest.len().min(10);
        let extra = rest.len() - rows;
        let title = self.t(Msg::OtherCountries);
        let names: Vec<String> = rest
            .iter()
            .take(rows)
            .map(|c| country_name(c.0, self.lang))
            .collect();

        let mut inner = p.measure(big, true, title);
        for (name, c) in names.iter().zip(rest) {
            inner = inner.max(
                size + 8.0 * s
                    + p.measure(small, false, name)
                    + 18.0 * s
                    + p.measure(small, true, &c.1.to_string()),
            );
        }
        let w = (inner + pad * 2.0).clamp(min_w, (420.0 * s).max(min_w));
        let h = pad
            + p.line_height(big)
            + 10.0 * s
            + rows as f32 * row
            + if extra > 0 { p.line_height(small) } else { 0.0 }
            + pad
            - 6.0 * s;
        let x = (right - w).max(v.area[0] + 8.0);
        let y = top.min(v.area[3] - h - 8.0).max(v.area[1] + 8.0);
        card(p, x, y, w, h, s);

        p.text(
            x + pad,
            y + pad - 3.0 * s,
            big,
            true,
            rgba(WHITE, 1.0),
            title,
        );
        let mut cy = y + pad - 3.0 * s + p.line_height(big) + 10.0 * s;
        p.rect(
            x + pad,
            cy - 6.0 * s,
            w - pad * 2.0,
            1.0,
            0.0,
            rgba(0xFFFFFF, 0.14),
        );
        for (name, c) in names.iter().zip(rest) {
            let cell = flags.cell(c.0);
            p.rect(
                x + pad - 1.0,
                cy - 1.0,
                size + 2.0,
                size + 2.0,
                size,
                rgba(0xFFFFFF, 0.28),
            );
            p.image(
                x + pad,
                cy,
                size,
                size,
                FlagAtlas::uv(cell),
                [1.0, 1.0, 1.0, 1.0],
                true,
            );
            let value = c.1.to_string();
            let vw = p.measure(small, true, &value);
            let ty = cy + (size - p.line_height(small)) * 0.5;
            let text = Self::fit(
                p,
                small,
                name,
                w - pad * 2.0 - size - 8.0 * s - vw - 14.0 * s,
            );
            p.text(
                x + pad + size + 8.0 * s,
                ty,
                small,
                false,
                rgba(WHITE, 0.95),
                &text,
            );
            p.text(x + w - pad - vw, ty, small, true, rgba(WHITE, 0.98), &value);
            cy += row;
        }
        if extra > 0 {
            let more = lang::fill(self.t(Msg::MoreCountries), &[&extra.to_string()]);
            p.text(x + pad, cy, small, false, rgba(DIM, 0.9), &more);
        }
        [x, y, w, h]
    }

    /// Panelin en alt satırı: süreç, balık ve bağlantı sayıları.
    fn stats_line(&self, v: &View) -> String {
        let snap = &v.world.snapshot;
        lang::fill(
            self.t(Msg::StatsLine),
            &[
                &snap.proc_count.to_string(),
                &v.world.fish.len().to_string(),
                &snap.conn_count.to_string(),
            ],
        )
    }

    /// Panelin genişliği: en uzun satırı (dile ve sayılara göre değişir) sığdıracak kadar.
    fn panel_width(&self, p: &mut Painter, v: &View) -> f32 {
        let s = v.scale;
        // Üst satır da sığmalı: başlık, (varsa) demo imi ve saat ya da gün adı. Uzun yazan dillerde
        // ("Sonnenuntergang", "Coucher du soleil") panel buna göre genişler.
        let small = 12.5 * s;
        let clock = if v.tod.is_empty() { "00:00" } else { v.tod };
        let tag = if v.demo {
            p.measure(10.5 * s, true, self.t(Msg::Demo)) + 32.0 * s
        } else {
            0.0
        };
        let head = p.measure(small, true, self.t(Msg::Aquarium))
            + tag
            + p.measure(small, false, clock)
            + 22.0 * s;
        let hosts = if self.multi_hosts(v) {
            296.0 * s
        } else {
            272.0 * s
        };
        hosts
            .max(p.measure(11.5 * s, false, &self.stats_line(v)) + 30.0 * s)
            .max(head + 30.0 * s)
    }

    /// More than one source machine: the panel shows one compact block per host.
    fn multi_hosts(&self, v: &View) -> bool {
        self.table && v.world.snapshot.hosts.len() > 1
    }

    /// Height of the host blocks (compact mode): a bar block per online host, one line otherwise.
    fn hosts_height(&self, row: f32, v: &View) -> f32 {
        let s = v.scale;
        v.world
            .snapshot
            .hosts
            .iter()
            .map(|h| {
                if h.status == HostStatus::Online {
                    row + 10.0 * s
                } else {
                    row + 3.0 * s
                }
            })
            .sum()
    }

    /// One compact block per host: dot + name, CPU % and memory, each with a thin bar below.
    fn draw_hosts(
        &self,
        p: &mut Painter,
        v: &View,
        x: f32,
        mut cy: f32,
        inner: f32,
        small: f32,
    ) -> f32 {
        let s = v.scale;
        let row = p.line_height(small);
        let (cpu_w, gap) = (inner * 0.40, 12.0 * s);
        let mem_x = x + cpu_w + gap;
        let mem_w = inner - cpu_w - gap;
        for host in &v.world.snapshot.hosts {
            let dot = match host.status {
                HostStatus::Online => GREEN,
                HostStatus::Connecting => WARM,
                HostStatus::Offline => RED,
            };
            let dot_y = cy + row * 0.5 - 2.5 * s;
            p.rect(x, dot_y, 5.0 * s, 5.0 * s, 2.5 * s, rgba(dot, 0.95));
            let tx = x + 10.0 * s;
            match host.status {
                HostStatus::Online => {
                    let (cpu, c, ccol) = self.cpu_or_load(host.load, host.ncpu, host.cpu);
                    let cpu = if host.load.is_some() {
                        format!("load {cpu}")
                    } else {
                        cpu
                    };
                    let cw = p.measure(small, true, &cpu);
                    let name = Self::fit(p, small, &host.name, cpu_w - 10.0 * s - cw - 6.0 * s);
                    p.text(tx, cy, small, true, rgba(WHITE, 0.97), &name);
                    p.text(x + cpu_w - cw, cy, small, true, rgba(WHITE, 0.97), &cpu);
                    let mem = format!(
                        "{} / {} {}",
                        self.num(host.mem_used_gb, 1),
                        self.num(host.mem_total_gb, 1),
                        self.t(Msg::UnitGb)
                    );
                    let mw = p.measure(small, false, &mem);
                    p.text(mem_x + mem_w - mw, cy, small, false, rgba(DIM, 0.95), &mem);
                    let by = cy + row + 1.0 * s;
                    let m = if host.mem_total_gb > 0.0 {
                        host.mem_used_gb / host.mem_total_gb
                    } else {
                        0.0
                    };
                    bar(p, x, by, cpu_w, 3.0 * s, c, ccol);
                    bar(p, mem_x, by, mem_w, 3.0 * s, m, load_color(m));
                    cy += row + 10.0 * s;
                }
                HostStatus::Connecting => {
                    let text = format!("{} …", host.name);
                    let text = Self::fit(p, small, &text, inner - 10.0 * s);
                    p.text(tx, cy, small, false, rgba(WARM, 0.7), &text);
                    cy += row + 3.0 * s;
                }
                HostStatus::Offline => {
                    let text = format!("{} \u{2014} {}", host.name, self.t(Msg::Offline));
                    let text = Self::fit(p, small, &text, inner - 10.0 * s);
                    p.text(tx, cy, small, false, rgba(DIM, 0.6), &text);
                    cy += row + 3.0 * s;
                }
            }
        }
        cy
    }

    fn draw_panel(&mut self, p: &mut Painter, flags: &mut FlagAtlas, v: &View) {
        let s = v.scale;
        let snap = &v.world.snapshot;
        let (pw, pad) = (self.panel_width(p, v), 15.0 * s);
        let x = v.area[2] - pw - 20.0 * s;
        let y = v.area[1] + 20.0 * s;
        let inner = pw - pad * 2.0;

        let totals = country_totals(snap);

        let small = 12.5 * s;
        let row = p.line_height(small);
        let flag_h = if totals.is_empty() {
            0.0
        } else {
            22.0 * s + 10.0 * s
        };
        let multi = self.multi_hosts(v);
        let load_h = if multi {
            self.hosts_height(row, v) + 4.0 * s
        } else {
            (row + 10.0 * s) * 2.0
        };
        let ph = pad + row + 9.0 * s + load_h + 6.0 * s + row + flag_h + pad - 2.0 * s;
        card(p, x, y, pw, ph, s);

        let mut cy = y + pad - 2.0 * s;
        p.text(
            x + pad,
            cy,
            small,
            true,
            rgba(ACCENT, 0.98),
            self.t(Msg::Aquarium),
        );
        let clock = if v.tod.is_empty() {
            let m = (v.hour * 60.0).round() as i32;
            format!("{:02}:{:02}", (m / 60).rem_euclid(24), m.rem_euclid(60))
        } else {
            v.tod.to_string()
        };
        let cw = p.measure(small, false, &clock);
        p.text(x + pw - pad - cw, cy, small, false, rgba(DIM, 0.95), &clock);
        if v.demo {
            let tag = self.t(Msg::Demo);
            let tw = p.measure(10.5 * s, true, tag);
            let tx = x + pw - pad - cw - tw - 20.0 * s;
            p.rect(
                tx - 6.0 * s,
                cy + 1.0 * s,
                tw + 12.0 * s,
                row - 2.0 * s,
                6.0 * s,
                rgba(WARM, 0.9),
            );
            p.text(tx, cy + 1.0 * s, 10.5 * s, true, rgba(0x1B1203, 1.0), tag);
        }
        cy += row + 9.0 * s;

        if multi {
            cy = self.draw_hosts(p, v, x + pad, cy, inner, small) + 4.0 * s;
            cy += 6.0 * s;
        } else {
            let (value, cpu, ccol) = self.cpu_or_load(snap.load, snap.ncpu, snap.cpu_total);
            let label = if snap.load.is_some() {
                "load"
            } else {
                self.t(Msg::Cpu)
            };
            p.text(x + pad, cy, small, false, rgba(DIM, 0.95), label);
            let vw = p.measure(small, true, &value);
            p.text(
                x + pw - pad - vw,
                cy,
                small,
                true,
                rgba(WHITE, 0.97),
                &value,
            );
            bar(p, x + pad, cy + row + 1.0 * s, inner, 4.0 * s, cpu, ccol);
            cy += row + 10.0 * s;

            let ram = if snap.mem_total_gb > 0.0 {
                snap.mem_used_gb / snap.mem_total_gb
            } else {
                0.0
            };
            let value = format!(
                "{} / {} {}",
                self.num(snap.mem_used_gb, 1),
                self.num(snap.mem_total_gb, 1),
                self.t(Msg::UnitGb)
            );
            p.text(
                x + pad,
                cy,
                small,
                false,
                rgba(DIM, 0.95),
                self.t(Msg::Memory),
            );
            let vw = p.measure(small, true, &value);
            p.text(
                x + pw - pad - vw,
                cy,
                small,
                true,
                rgba(WHITE, 0.97),
                &value,
            );
            bar(
                p,
                x + pad,
                cy + row + 1.0 * s,
                inner,
                4.0 * s,
                ram,
                load_color(ram),
            );
            cy += row + 10.0 * s + 6.0 * s;
        }

        let stats = self.stats_line(v);
        p.text(x + pad, cy, 11.5 * s, false, rgba(DIM, 0.95), &stats);
        cy += row + 8.0 * s;

        // Bayrak satırı. İmleç bir bayrağın üstündeyse o bayrak vurgulanır ve panelin altında
        // o ülkeye bağlanan programların listesi açılır.
        let mut hover = None;
        let mut shown = 0;
        if !totals.is_empty() {
            let size = 22.0 * s;
            let items = self.flag_layout(p, x + pad, size, &totals, 6, inner - 24.0 * s, s);
            shown = items
                .iter()
                .filter(|i| matches!(i.kind, FlagHover::Country(_)))
                .count();
            if let Some((mx, my)) = v.cursor {
                // Bayraklar küçük hedeflerdir: çevrelerinde biraz pay bırakılır.
                let m = 4.0 * s;
                if my >= cy - m && my <= cy + size + m {
                    hover = items
                        .iter()
                        .find(|i| mx >= i.x - m && mx <= i.x + i.w + m)
                        .map(|i| i.kind);
                }
            }
            self.flag_draw(p, flags, &items, cy, size, s, hover);
        }
        self.panel_rect = Some([x, y, pw, ph]);
        self.flag_hover = hover;
        self.card_rect = match hover {
            Some(FlagHover::Country(code)) => {
                Some(self.draw_country_card(p, flags, v, x + pw, y + ph + 8.0 * s, pw, code))
            }
            Some(FlagHover::More) => Some(self.draw_more_card(
                p,
                flags,
                v,
                x + pw,
                y + ph + 8.0 * s,
                pw,
                &totals[shown.min(totals.len())..],
            )),
            None => None,
        };
    }

    fn draw_tooltip(&self, p: &mut Painter, flags: &mut FlagAtlas, v: &View) {
        // Pills follow a real pointer, never a fish that became hovered without one.
        let Some(_) = v.cursor else { return };
        let Some(id) = v.world.hovered else { return };
        let Some(f) = v.world.fish_by_id(id) else {
            return;
        };
        let s = v.scale;
        let e = &f.info;

        let title = Self::title_of(f).to_string();
        let mut sub = e.name.clone();
        if e.category == Category::SystemHost {
            sub.push_str(&format!("  ·  PID {}", e.pid));
        } else if e.procs > 1 {
            sub.push_str(&format!(
                "  ·  {}",
                lang::fill(self.t(Msg::ProcessCount), &[&e.procs.to_string()])
            ));
        }
        sub.push_str(&format!("  ·  {}", self.t(f.species.name())));

        let (big, small) = (16.5 * s, 12.5 * s);
        let pad = 14.0 * s;
        let row = p.line_height(small);
        let label_w = [Msg::Connections, Msg::Cpu, Msg::Memory]
            .into_iter()
            .map(|m| p.measure(small, false, self.t(m)))
            .fold(0.0f32, f32::max)
            + 16.0 * s;
        let width = (p.measure(big, true, &title))
            .max(p.measure(small, false, &sub))
            .max(label_w + 150.0 * s)
            .max(236.0 * s)
            + pad * 2.0;
        let flags_h = if e.countries.is_empty() {
            0.0
        } else {
            24.0 * s + 8.0 * s
        };
        let names_h = if e.countries.is_empty() { 0.0 } else { row };
        let height = pad
            + p.line_height(big)
            + row
            + 10.0 * s
            + (row + 5.0 * s) * 3.0
            + flags_h
            + names_h
            + pad
            - 4.0 * s;

        // İmlecin sağ altına; ekrandan taşarsa öbür yana alınır.
        let anchor = v
            .cursor
            .or_else(|| v.cam.project(f.pos, v.w, v.h).map(|q| (q.0.x, q.0.y)))
            .unwrap_or((v.w * 0.5, v.h * 0.5));
        let mut x = anchor.0 + 20.0 * s;
        let mut y = anchor.1 + 22.0 * s;
        if x + width > v.w - 8.0 {
            x = anchor.0 - width - 20.0 * s;
        }
        if y + height > v.h - 8.0 {
            y = anchor.1 - height - 16.0 * s;
        }
        let (x, y) = (x.max(8.0), y.max(8.0));
        let fade = f.hover.clamp(0.0, 1.0);
        if fade < 0.05 {
            return;
        }
        card(p, x, y, width, height, s);

        let mut cy = y + pad - 3.0 * s;
        p.text(x + pad, cy, big, true, rgba(WHITE, 1.0), &title);
        cy += p.line_height(big);
        p.text(x + pad, cy, small, false, rgba(DIM, 0.95), &sub);
        cy += row + 10.0 * s;
        p.rect(
            x + pad,
            cy - 5.0 * s,
            width - pad * 2.0,
            1.0,
            0.0,
            rgba(0xFFFFFF, 0.14),
        );

        let value_x = x + pad + label_w;
        let total = v.world.snapshot.mem_total_gb * 1024.0;
        let share = if total > 0.0 {
            e.mem_mb / total * 100.0
        } else {
            0.0
        };
        p.text(
            x + pad,
            cy,
            small,
            false,
            rgba(DIM, 0.95),
            self.t(Msg::Memory),
        );
        let w1 = p.text(
            value_x,
            cy,
            small,
            true,
            rgba(WHITE, 0.98),
            &self.mem(e.mem_mb),
        );
        p.text(
            value_x + w1 + 8.0 * s,
            cy,
            small,
            false,
            rgba(DIM, 0.9),
            &self.pct(share),
        );
        cy += row + 5.0 * s;

        p.text(x + pad, cy, small, false, rgba(DIM, 0.95), self.t(Msg::Cpu));
        let w1 = p.text(
            value_x,
            cy,
            small,
            true,
            rgba(WHITE, 0.98),
            &self.pct(e.cpu),
        );
        let bx = value_x + w1.max(42.0 * s) + 10.0 * s;
        let frac = e.cpu / 100.0;
        bar(
            p,
            bx,
            cy + row * 0.5 - 2.0 * s,
            (x + width - pad - bx).max(20.0),
            4.0 * s,
            frac.sqrt(),
            load_color(frac * 2.0),
        );
        cy += row + 5.0 * s;

        p.text(
            x + pad,
            cy,
            small,
            false,
            rgba(DIM, 0.95),
            self.t(Msg::Connections),
        );
        let conns = if e.conns == 0 {
            self.t(Msg::NoConnections).to_string()
        } else {
            e.conns.to_string()
        };
        p.text(
            value_x,
            cy,
            small,
            true,
            rgba(WHITE, if e.conns == 0 { 0.6 } else { 0.98 }),
            &conns,
        );
        cy += row + 5.0 * s + 3.0 * s;

        if !e.countries.is_empty() {
            let items = self.flag_layout(
                p,
                x + pad,
                24.0 * s,
                &e.countries,
                6,
                width - pad * 2.0 - 26.0 * s,
                s,
            );
            self.flag_draw(p, flags, &items, cy, 24.0 * s, s, None);
            cy += 24.0 * s + 6.0 * s;
            // En çok bağlanılan ülkelerin adları.
            let names: Vec<String> = e
                .countries
                .iter()
                .take(3)
                .map(|c| country_name(c.0, self.lang))
                .collect();
            let mut line = names.join(", ");
            let max_w = width - pad * 2.0;
            while p.measure(11.5 * s, false, &line) > max_w && line.chars().count() > 4 {
                let cut: String = line.chars().take(line.chars().count() - 4).collect();
                line = format!("{}…", cut.trim_end_matches([',', ' ']));
            }
            p.text(x + pad, cy, 11.5 * s, false, rgba(DIM, 0.9), &line);
        }
    }

    fn draw_toasts(&self, p: &mut Painter, v: &View) {
        let s = v.scale;
        let px = 13.0 * s;
        let h = 28.0 * s;
        // Duvar kâğıdı modunda görev çubuğunun üstünde kalsın.
        let mut y = v.area[3] - (if v.wallpaper { 78.0 } else { 26.0 }) * s - h;
        // Yardım satırı aynı hizada, ortada durur; uzun yazan dillerde sola kadar uzanır.
        // Görünürken bildirimler onun üstüne çıkar.
        if self.help > 0.0 {
            y -= p.line_height(12.5 * s) + 12.0 * s + 8.0 * s;
        }
        for t in self.toasts.iter().rev() {
            let alpha = (t.age / 0.3).min(1.0) * ((TOAST_LIFE - t.age) / 0.8).clamp(0.0, 1.0);
            let w = p.measure(px, false, &t.text) + 46.0 * s;
            let x = v.area[0] + 22.0 * s;
            p.rect(x, y, w, h, h * 0.5, rgba(0x05121F, 0.74 * alpha));
            let (sign, color) = match t.kind {
                ToastKind::Joined => ("+", GREEN),
                ToastKind::Left => ("–", RED),
                ToastKind::Grew => ("↑", WARM),
            };
            p.rect(
                x + 6.0 * s,
                y + 5.0 * s,
                h - 10.0 * s,
                h - 10.0 * s,
                h,
                rgba(color, 0.9 * alpha),
            );
            let sw = p.measure(px, true, sign);
            p.text(
                x + 6.0 * s + (h - 10.0 * s - sw) * 0.5,
                y + (h - p.line_height(px)) * 0.5 - 1.0,
                px,
                true,
                rgba(0x04121C, alpha),
                sign,
            );
            p.text(
                x + h + 2.0 * s,
                y + (h - p.line_height(px)) * 0.5,
                px,
                false,
                rgba(WHITE, 0.95 * alpha),
                &t.text,
            );
            y -= h + 6.0 * s;
        }
    }

    fn draw_help(&self, p: &mut Painter, v: &View) {
        if self.help <= 0.0 {
            return;
        }
        let s = v.scale;
        let alpha = (self.help / 1.2).min(1.0);
        let text = self.t(if v.wallpaper {
            Msg::HelpWallpaper
        } else {
            Msg::HelpWindow
        });
        let mut px = 12.5 * s;
        let mut w = p.measure(px, false, text);
        let room = v.area[2] - v.area[0];
        if w > room - 60.0 {
            px *= (room - 60.0) / w;
            w = p.measure(px, false, text);
        }
        let h = p.line_height(px) + 12.0 * s;
        let x = v.area[0] + (room - w) * 0.5;
        let y = v.area[3] - (if v.wallpaper { 78.0 } else { 26.0 }) * s - h;
        p.rect(
            x - 16.0 * s,
            y,
            w + 32.0 * s,
            h,
            h * 0.5,
            rgba(0x05121F, 0.7 * alpha),
        );
        p.text(x, y + 6.0 * s, px, false, rgba(WHITE, 0.92 * alpha), text);
    }

    fn draw_notice(&self, p: &mut Painter, v: &View) {
        let Some((text, left)) = &self.notice else {
            return;
        };
        let s = v.scale;
        let alpha = (left / 0.5).min(1.0);
        let px = 14.0 * s;
        let w = p.measure(px, true, text);
        let h = p.line_height(px) + 14.0 * s;
        let x = v.area[0] + (v.area[2] - v.area[0] - w) * 0.5;
        let y = v.area[1] + 26.0 * s;
        p.rect(
            x - 18.0 * s,
            y,
            w + 36.0 * s,
            h,
            h * 0.5,
            rgba(0x05121F, 0.78 * alpha),
        );
        p.text(x, y + 7.0 * s, px, true, rgba(WHITE, 0.97 * alpha), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::{cc, ProcEntry};

    fn entry(name: &str, detail: &str, category: Category, countries: &[(&str, u32)]) -> ProcEntry {
        let countries: Vec<(u16, u32)> = countries.iter().map(|(c, n)| (cc(c), *n)).collect();
        ProcEntry {
            key: name.to_lowercase(),
            name: name.to_string(),
            detail: detail.to_string(),
            category,
            school: category == Category::SystemHost,
            mem_mb: 10.0,
            mem_pct: 0.0,
            cpu: 0.0,
            disk_pct: 0.0,
            procs: 1,
            pid: 1,
            conns: countries.iter().map(|c| c.1).sum(),
            countries,
            fresh: Vec::new(),
        }
    }

    fn sample() -> Snapshot {
        Snapshot {
            entries: vec![
                entry(
                    "code.exe",
                    "Visual Studio Code",
                    Category::Dev,
                    &[("US", 19)],
                ),
                entry(
                    "chrome.exe",
                    "Google Chrome",
                    Category::Browser,
                    &[("US", 3), ("CA", 3), ("GB", 3)],
                ),
                entry("ChatGPT.exe", "", Category::Chat, &[("CA", 5), ("US", 1)]),
                entry(
                    "svchost.exe",
                    "wuauserv",
                    Category::SystemHost,
                    &[("NL", 1)],
                ),
                entry("svchost.exe", "", Category::SystemHost, &[("NL", 2)]),
                entry("svchost.exe", "", Category::SystemHost, &[("NL", 1)]),
                entry("notepad.exe", "", Category::Office, &[]),
            ],
            cpu_total: 5.0,
            mem_used_gb: 8.0,
            mem_total_gb: 16.0,
            proc_count: 7,
            conn_count: 38,
            load: None,
            ncpu: 0,
            hosts: Vec::new(),
        }
    }

    #[test]
    fn countries_are_totalled_across_programs() {
        let totals = country_totals(&sample());
        assert_eq!(
            totals,
            vec![(cc("US"), 23), (cc("CA"), 8), (cc("NL"), 4), (cc("GB"), 3)]
        );
    }

    #[test]
    fn a_country_lists_the_programs_connected_to_it() {
        let snap = sample();
        // Çoktan aza; dosya adındaki ".exe" atılır, bilinen programlar okunaklı adıyla.
        assert_eq!(
            programs_for(&snap, cc("CA")),
            vec![("ChatGPT".to_string(), 5), ("Google Chrome".to_string(), 3)]
        );
        assert_eq!(
            programs_for(&snap, cc("US")),
            vec![
                ("Visual Studio Code".to_string(), 19),
                ("Google Chrome".to_string(), 3),
                ("ChatGPT".to_string(), 1)
            ]
        );
        // Hizmet barındırıcıları hizmet adıyla; adı bilinmeyenler tek satırda toplanır.
        assert_eq!(
            programs_for(&snap, cc("NL")),
            vec![
                ("svchost".to_string(), 3),
                ("svchost · wuauserv".to_string(), 1)
            ]
        );
        assert!(programs_for(&snap, cc("JP")).is_empty());
        // Her ülkenin listesindeki toplam, paneldeki sayıyla aynı olmalı.
        for (code, total) in country_totals(&snap) {
            assert_eq!(
                programs_for(&snap, code).iter().map(|p| p.1).sum::<u32>(),
                total
            );
        }
    }

    #[test]
    fn cursor_over_the_panel_is_detected_only_while_the_panel_is_shown() {
        let mut hud = Hud::new();
        assert!(!hud.over_panel(Some((100.0, 50.0))));
        hud.panel_rect = Some([80.0, 20.0, 200.0, 150.0]);
        assert!(hud.over_panel(Some((100.0, 50.0))));
        assert!(!hud.over_panel(Some((79.0, 50.0))));
        assert!(!hud.over_panel(Some((100.0, 171.0))));
        assert!(!hud.over_panel(None));
        hud.panel = false;
        assert!(!hud.over_panel(Some((100.0, 50.0))));
    }
}
