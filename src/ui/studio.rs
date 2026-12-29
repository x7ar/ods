//! The page where cameras, texts, pictures, keys and figures are arranged on a screen. What is seen
//! here is drawn by the same code as in recordings. The editor arranges them with the same handles.
use crate::lang;
use crate::studio::hide::Watcher;
use crate::studio::paint::{HOLLOW, LATEST, Painter, turned};
use crate::studio::window::SCREEN;
use crate::studio::{self, INKS, Kind, Layer, OWN, STILL, TO_LEFT, TO_RIGHT, camera, model, pad};
use crate::ui::gfx::*;
use crate::ui::pages::{FOLDER, GAME, PLAY, TRASH, screen_name};
use crate::ui::pictures::Pic;
use crate::ui::*;

const CAMERA: char = '\u{e722}';
const LETTERS: char = '\u{e8d2}';
const PICTURE: char = '\u{eb9f}';
const KEYS: char = '\u{e765}';
const FACE: char = '\u{e76e}';
const NOTE: char = '\u{ec4f}';
const WINDOW_SIGN: char = '\u{e737}';
const CLOCK: char = '\u{e823}';
const SHAPE: char = '\u{e739}';
const BLUR: char = '\u{ed1a}';
const UNDO: char = '\u{e7a7}';
const REDO: char = '\u{e7a6}';
const COPY: char = '\u{e8c8}';
const UP: char = '\u{e74a}';
const DOWN: char = '\u{e74b}';
const LOCK: char = '\u{e72e}';
const UNLOCK: char = '\u{e785}';
const FULL: char = '\u{e740}';
/// On one screen.
const MOST_LAYERS: usize = 16;

#[derive(Default)]
pub struct Studio {
    /// Which screen, counted from 0.
    screen: usize,
    chosen: Option<usize>,
    painter: Option<Painter>,
    watcher: Option<(Vec<String>, Watcher)>,
    cameras: Vec<String>,
    /// The layers as they were last saved, those before, and those that were taken back.
    saved: Option<Vec<Layer>>,
    undo: Vec<Vec<Layer>>,
    redo: Vec<Vec<Layer>>,
    /// When the keyboard last moved a layer, which is saved once it rests.
    nudged: Option<Instant>,
}

impl Studio {
    /// Whether it holds something that costs time while nobody looks.
    pub fn busy(&self) -> bool {
        self.painter.is_some()
    }

    /// Whether something was moved that is not saved yet.
    pub fn unsaved(&self) -> bool {
        self.nudged.is_some()
    }
}

/// Where a drag began: the mouse, the layer and its box, and which handle: -1, 0 or 1 to the right
/// and down. Both 0 is the layer itself.
#[derive(Clone)]
pub struct Grip {
    x: f32,
    y: f32,
    was: Layer,
    area: Rect,
    at: (f32, f32),
}

pub fn face(kind: Kind) -> (char, &'static str) {
    match kind {
        Kind::Camera => (CAMERA, "كاميرا"),
        Kind::Text => (LETTERS, "نص"),
        Kind::Image => (PICTURE, "صورة أو GIF"),
        Kind::Keys => (KEYS, "كيبورد وماوس"),
        Kind::Pad => (GAME, "كنترولر"),
        Kind::Figure => (FACE, "شخصية 3D"),
        Kind::Music => (NOTE, "أغنية Spotify"),
        Kind::Window => (WINDOW_SIGN, "برنامج أو شاشة"),
        Kind::Clock => (CLOCK, "ساعة"),
        Kind::Shape => (SHAPE, "شكل"),
        Kind::Blur => (BLUR, "تمويه"),
    }
}

/// A place on a box that is turned around its middle; from -1 to 1 in both directions.
fn spot(r: Rect, turn: f32, (sx, sy): (f32, f32)) -> (f32, f32) {
    let (sin, cos) = turn.to_radians().sin_cos();
    let (x, y) = (sx * r.w / 2.0, sy * r.h / 2.0);
    (r.x + r.w / 2.0 + x * cos - y * sin, r.y + r.h / 2.0 + x * sin + y * cos)
}

/// The line close to `v`, if there is one.
fn near(v: f32, lines: &[f32]) -> Option<f32> {
    lines.iter().copied().filter(|l| (l - v).abs() < 6.0).min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()))
}

/// The layer after the mouse has moved from where the drag began to (x, y). It holds on to `lines`,
/// upright and lying ones, and says which it touches.
fn dragged(g: &Grip, (x, y): (f32, f32), view: Rect, lines: &[Vec<f32>; 2], loose: bool) -> (Layer, [Option<f32>; 2]) {
    let (mut l, r, turn) = (g.was.clone(), g.area, g.was.turn);
    let (dx, dy) = (x - g.x, y - g.y);
    let mut touches = [None; 2];
    if g.at == (0.0, 0.0) {
        let around = turned(r, turn);
        let mut stick = |i: usize, from: f32, size: f32, by: f32| {
            let parts = [0.0, size / 2.0, size];
            let best = parts.iter().filter_map(|p| near(from + p + by, &lines[i]).map(|t| (t, t - from - p)));
            let best = best.min_by(|a, b| (a.1 - by).abs().total_cmp(&(b.1 - by).abs()));
            touches[i] = best.map(|b| b.0);
            best.map_or(by, |b| b.1)
        };
        let (dx, dy) = (stick(0, around.x, around.w, dx), stick(1, around.y, around.h, dy));
        // From the box and not from the layer, whose place is rounded.
        (l.x, l.y) = ((l.x + dx / view.w).clamp(0.0, 1.0), (l.y + dy / view.h).clamp(0.0, 1.0));
        return (l, touches);
    }
    // The other side stays where it is; everything is measured from there, along the layer's own sides.
    let still = spot(r, turn, (-g.at.0, -g.at.1));
    let hand = spot(r, turn, g.at);
    let (sin, cos) = turn.to_radians().sin_cos();
    let mut to = (hand.0 + dx, hand.1 + dy);
    let both = g.at.0 != 0.0 && g.at.1 != 0.0;
    if turn == 0.0 {
        if g.at.0 != 0.0 {
            touches[0] = near(to.0, &lines[0]);
        }
        if g.at.1 != 0.0 {
            touches[1] = near(to.1, &lines[1]);
        }
        if both && !loose {
            // Its shape stays, so only one of them can be reached.
            let far = |i: usize, v: f32| touches[i].map_or(f32::MAX, |t| (t - v).abs());
            touches[if far(0, to.0) <= far(1, to.1) { 1 } else { 0 }] = None;
        }
        to = (touches[0].unwrap_or(to.0), touches[1].unwrap_or(to.1));
    }
    let v = (to.0 - still.0, to.1 - still.1);
    let v = ((v.0 * cos + v.1 * sin) * g.at.0, (v.1 * cos - v.0 * sin) * g.at.1);
    let words = matches!(l.kind, Kind::Text | Kind::Clock);
    let (mut w, mut h) = (r.w, r.h);
    if both && !loose {
        let part = match touches {
            [Some(_), _] => v.0 / r.w,
            [_, Some(_)] => v.1 / r.h,
            _ => (v.0 * r.w + v.1 * r.h) / (r.w * r.w + r.h * r.h),
        };
        let (low, high) = if words { (0.015, 0.4) } else { (0.02, 1.0) };
        l.size = (l.size * part.max(0.0)).clamp(low, high);
        let part = l.size / g.was.size;
        (w, h) = (w * part, h * part);
    } else {
        if g.at.0 != 0.0 {
            w = v.0.max(12.0).min(view.w);
        }
        if g.at.1 != 0.0 {
            h = v.1.max(12.0);
        }
        l.size = (w / view.w).clamp(0.02, 1.0);
        l.ratio = Some((w / h).clamp(0.05, 20.0));
    }
    let (x, y) = (g.at.0 * w / 2.0, g.at.1 * h / 2.0);
    if !(words && (l.motion == TO_LEFT || l.motion == TO_RIGHT)) {
        l.x = ((still.0 + x * cos - y * sin - view.x) / view.w).clamp(0.0, 1.0);
    }
    l.y = ((still.1 + x * sin + y * cos - view.y) / view.h).clamp(0.0, 1.0);
    (l, touches)
}

/// The layers of one screen for another one. One that shows the other screen shows this one there.
fn moved(list: &[Layer], from: u32, to: u32) -> Vec<Layer> {
    let mine = list.iter().filter(|l| l.screen == from).cloned();
    mine.map(|mut l| {
        l.screen = to;
        if l.kind == Kind::Window && l.text == format!("{SCREEN}{to}") {
            l.text = format!("{SCREEN}{from}");
        }
        l
    })
    .collect()
}

impl Ui {
    /// Saves the layers and remembers how they were.
    fn save_layers(&mut self) {
        let now = self.state.cfg.layers.clone();
        self.studio.nudged = None;
        if let Some(old) = self.studio.saved.replace(now.clone())
            && old != now
        {
            self.studio.undo.push(old);
            self.studio.redo.clear();
        }
        self.set("layers", studio::write(&now));
    }

    /// Before the page is left.
    pub fn finish_studio(&mut self) {
        if self.studio.unsaved() {
            self.save_layers();
        }
    }

    /// Takes the last change back, or brings it back again.
    fn step_layers(&mut self, back: bool) {
        let s = &mut self.studio;
        let Some(other) = if back { &mut s.undo } else { &mut s.redo }.pop() else { return };
        if back { &mut s.redo } else { &mut s.undo }.push(self.state.cfg.layers.clone());
        (s.saved, s.chosen, s.nudged) = (Some(other.clone()), None, None);
        self.set("layers", studio::write(&other));
        self.state.cfg.layers = other;
        self.forget_typing();
        self.again = true;
    }

    /// The user has picked this file for the chosen layer, or for a new one.
    pub fn pictured(&mut self, kind: Kind, path: PathBuf) {
        let text = path.to_string_lossy().into_owned();
        if self.page == Page::Editor {
            return self.picture_in_editor(kind, text);
        }
        let screen = self.studio.screen as u32 + 1;
        let layers = &mut self.state.cfg.layers;
        let at = self.studio.chosen.filter(|i| layers.get(*i).is_some_and(|l| l.kind == kind)).unwrap_or_else(|| {
            layers.push(Layer::new(screen, kind, ""));
            layers.len() - 1
        });
        layers[at].take(text);
        self.studio.chosen = Some(at);
        self.save_layers();
    }

    pub fn studio_page(&mut self, r: Rect) {
        let count = self.state.screens.len().max(1);
        self.studio.screen = self.studio.screen.min(count - 1);
        let screen = self.studio.screen;
        if self.studio.chosen.is_some_and(|i| self.state.cfg.layers.get(i).is_none_or(|l| l.screen != screen as u32 + 1)) {
            self.studio.chosen = None;
        }
        if self.studio.saved.is_none() {
            self.studio.saved = Some(self.state.cfg.layers.clone());
        }
        self.scrolled("studio", r, 1400.0, |u, col| {
            let th = u.th;
            let mut head = col.top(66.0);
            if count > 1 {
                let names: Vec<String> = (0..count).map(screen_name).collect();
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let w = 118.0 * count as f32;
                if let Some(i) = u.choice(id("studio-screen", 0), head.left(w).middle(w, 42.0), &names, Some(screen)) {
                    (u.studio.screen, u.studio.chosen) = (i, None);
                }
            }
            u.label(head.top(40.0), "الاستديو", TITLE, th.text);
            u.label(head, "أضف اللي تبي فوق الشاشة، واسحبه لمكانه. يطلع بالتسجيل بس، وما تشوفه وأنت تلعب.", BODY, th.muted);
            col.top(16.0);

            let side_w = 330.0;
            let rect = u.state.screens.get(screen).map(|s| s.rect).unwrap_or_default();
            let ratio = (rect.right - rect.left).max(16) as f32 / (rect.bottom - rect.top).max(9) as f32;
            let w = col.w - side_w - 22.0;
            let tall = w / ratio;
            let mut side = Rect { x: col.x, w: side_w, y: col.y, h: 0.0 };
            let view = Rect { x: col.end() - w, w, y: col.y, h: tall };
            u.plain(|u| u.board(view, screen, rect));
            let mut rows = Rect { y: view.foot() + 14.0, h: 40.0, ..view };
            u.layer_tools(&mut rows, view, screen, ratio);
            rows = Rect { y: rows.foot() + 16.0, h: 26.0, ..view };
            u.label(rows, "أضف", BODY.bold(), th.text);
            rows = Rect { y: rows.foot() + 6.0, h: 44.0, ..view };
            let full = u.state.cfg.layers.iter().filter(|l| l.screen == screen as u32 + 1).count() >= MOST_LAYERS;
            for (i, (kind, _)) in Kind::ALL.into_iter().enumerate() {
                let (icon, name) = face(kind);
                let b = flow(&mut rows, view, u.fit(true, name));
                if u.tool(id("add-layer", i), b, icon, name, "", !full) {
                    u.add_layer(kind, screen);
                }
            }
            u.layer_list(&mut side, screen);
            u.layer_side(&mut side, screen);
            col.top((rows.foot() - col.y).max(side.y - col.y) + 26.0);

            u.label(col.top(34.0), "وين تنحط هذي الأشياء؟", HEAD, th.text);
            col.top(6.0);
            let card = col.top(84.0);
            u.card(card);
            let mut c = card.pad(20.0, 12.0);
            let apart = u.state.cfg.layers_apart;
            let ways = ["داخل الفيديو", "منفصلة"];
            if let Some(k) = u.choice(id("layers-apart", 0), c.left(270.0).middle(270.0, 42.0), &ways, Some(apart as usize)) {
                u.set("layers_apart", if k == 1 { "yes" } else { "no" });
            }
            c.left(14.0);
            let mut c = c.middle(c.w, 48.0);
            let (first, then) = if apart {
                ("تقدر تحركها وتغيرها وتشيلها من المحرر.", "المقطع نفسه ينحفظ بدونها، وتطلع إذا صدّرته من المحرر.")
            } else {
                ("تنحفظ جزء من الفيديو، وما تتغير بعدها.", "اختر \"منفصلة\" إذا تبي تعدلها من المحرر بعد التسجيل.")
            };
            u.label(c.top(24.0), first, BODY, th.text);
            u.label(c, then, SMALL, th.muted);
            col.top(26.0);

            u.label(col.top(34.0), "برامج مخفية", HEAD, th.text);
            u.label(col.top(26.0), "ما تظهر بأي تسجيل: مكانها يتغطى بلون غامق، حتى وأنت تحركها أو تبدل بين البرامج.", BODY, th.muted);
            col.top(10.0);
            let hidden = u.state.cfg.hidden.clone();
            u.programs_card(col, "hidden", &hidden, "اخفِ برنامج", "افتح البرنامج أول، وبيطلع لك هنا.");
        });
        self.studio_keys(screen);
        if self.studio.nudged.is_some_and(|t| t.elapsed().as_secs_f32() > 0.4) {
            self.save_layers();
        }
        let moving = self.state.cfg.layers.iter().any(|l| l.screen == screen as u32 + 1 && l.moves());
        let looking = unsafe { GetForegroundWindow() } == self.hwnd;
        unsafe { SetTimer(Some(self.hwnd), 3, if moving && looking { 33 } else { 500 }, None) };
    }

    fn add_layer(&mut self, kind: Kind, screen: usize) {
        if kind == Kind::Image {
            self.studio.chosen = None;
            return self.send("picture");
        }
        let text = if kind == Kind::Text { lang::tr("اكتب هنا") } else { "" };
        self.state.cfg.layers.push(Layer::new(screen as u32 + 1, kind, text));
        self.studio.chosen = Some(self.state.cfg.layers.len() - 1);
        (self.type_now, self.layer_tab) = (kind == Kind::Text, 0);
        if kind == Kind::Window {
            // For the list of what is open.
            self.send("refresh");
        }
        self.save_layers();
    }

    fn drop_layer(&mut self, i: usize) {
        self.state.cfg.layers.remove(i);
        self.studio.chosen = None;
        self.forget_typing();
        self.save_layers();
    }

    fn repeat_layer(&mut self, i: usize, screen: usize) {
        if self.state.cfg.layers.iter().filter(|l| l.screen == screen as u32 + 1).count() >= MOST_LAYERS {
            return;
        }
        let mut l = self.state.cfg.layers[i].clone();
        (l.x, l.y, l.locked) = ((l.x + 0.03) % 1.0, (l.y + 0.03) % 1.0, false);
        self.state.cfg.layers.push(l);
        self.studio.chosen = Some(self.state.cfg.layers.len() - 1);
        self.save_layers();
    }

    fn studio_keys(&mut self, screen: usize) {
        let Some(key) = self.input.key.map(VIRTUAL_KEY) else { return };
        match (key, self.input.ctrl) {
            (VK_Z, true) => return self.step_layers(!self.input.shift),
            (VK_Y, true) => return self.step_layers(false),
            _ => {}
        }
        let Some(i) = self.studio.chosen else { return };
        match (key, self.input.ctrl) {
            (VK_D, true) => self.repeat_layer(i, screen),
            (VK_DELETE | VK_BACK, false) => self.drop_layer(i),
            (VK_ESCAPE, _) => (self.studio.chosen, self.again) = (None, true),
            (VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN, false) if !self.state.cfg.layers[i].locked => {
                let r = self.state.screens.get(screen).map(|s| s.rect).unwrap_or_default();
                let step = if self.input.shift { 10.0 } else { 1.0 };
                let (x, y) = (step / (r.right - r.left).max(1) as f32, step / (r.bottom - r.top).max(1) as f32);
                let l = &mut self.state.cfg.layers[i];
                match key {
                    VK_LEFT => l.x -= x,
                    VK_RIGHT => l.x += x,
                    VK_UP => l.y -= y,
                    _ => l.y += y,
                }
                (l.x, l.y) = (l.x.clamp(0.0, 1.0), l.y.clamp(0.0, 1.0));
                (self.studio.nudged, self.again) = (Some(Instant::now()), true);
            }
            _ => return,
        }
        self.input.key = None;
    }

    /// What can be done with the chosen layer, and with all of the screen.
    fn layer_tools(&mut self, rows: &mut Rect, view: Rect, screen: usize, ratio: f32) {
        let (undo, redo) = (!self.studio.undo.is_empty(), !self.studio.redo.is_empty());
        for (k, icon, name, useful) in [(0, UNDO, "تراجع", undo), (1, REDO, "أعد", redo)] {
            let b = flow(rows, view, self.fit(true, name));
            if self.tool(id("layers-back", k), b, icon, name, "", useful) {
                self.step_layers(k == 0);
            }
        }
        if let Some(i) = self.studio.chosen {
            let l = self.state.cfg.layers[i].clone();
            // The next one above it and below it on the same screen.
            let all = &self.state.cfg.layers;
            let above = (i + 1..all.len()).find(|k| all[*k].screen == l.screen);
            let below = (0..i).rev().find(|k| all[*k].screen == l.screen);
            let lock = if l.locked { (UNLOCK, "فكّه") } else { (LOCK, "ثبّته") };
            let tools = [
                (COPY, "كرّره", true),
                (UP, "قدّمه", above.is_some()),
                (DOWN, "رجّعه ورا", below.is_some()),
                (lock.0, lock.1, true),
                (FULL, "املأ الشاشة", l.free() && !l.locked),
            ];
            for (k, (icon, name, useful)) in tools.into_iter().enumerate() {
                let b = flow(rows, view, self.fit(true, name));
                if !self.tool(id("layer-tool", k), b, icon, name, "", useful) {
                    continue;
                }
                match (k, above, below) {
                    (0, ..) => return self.repeat_layer(i, screen),
                    (1, Some(to), _) | (2, _, Some(to)) => {
                        self.state.cfg.layers.swap(i, to);
                        self.studio.chosen = Some(to);
                    }
                    (3, ..) => self.state.cfg.layers[i].locked ^= true,
                    _ => {
                        let l = &mut self.state.cfg.layers[i];
                        (l.x, l.y, l.size, l.ratio, l.turn, l.round) = (0.5, 0.5, 1.0, Some(ratio), 0.0, Some(0.0));
                    }
                }
                return self.save_layers();
            }
        }
        // All of this screen for the others, or theirs for this one while it is empty.
        let (here, count) = (screen as u32 + 1, self.state.screens.len() as u32);
        let has = |u: &Ui, s: u32| u.state.cfg.layers.iter().any(|l| l.screen == s);
        let empty = !has(self, here);
        for other in (1..=count).filter(|s| *s != here) {
            let (from, to) = if empty { (other, here) } else { (here, other) };
            if !has(self, from) {
                continue;
            }
            let name = if empty {
                say!("انسخ من الشاشة {from}", "Copy from screen {from}")
            } else {
                say!("انسخ الكل للشاشة {to}", "Copy all to screen {to}")
            };
            let b = flow(rows, view, self.fit(true, &name));
            if self.button(id("copy-all", other as usize), b, Some(COPY), &name, Look::Plain) {
                let new = moved(&self.state.cfg.layers, from, to);
                self.state.cfg.layers.retain(|l| l.screen != to);
                self.state.cfg.layers.extend(new);
                (self.studio.screen, self.studio.chosen) = (to as usize - 1, None);
                self.save_layers();
                return self.toast(say!(
                    "صارت الشاشة {to} مثل الشاشة {from}. إذا ما عجبك اضغط تراجع.",
                    "Screen {to} is now like screen {from}. Undo brings the old one back."
                ));
            }
        }
    }

    /// The screen with its layers, which can be dragged.
    fn board(&mut self, view: Rect, screen: usize, rect: RECT) {
        self.g().fill(view, 0.0, rgb(0));
        let picture = self.pics.get(&Pic::Screen(screen)).0;
        if let Some(b) = &picture {
            self.g().stretch(view, b, 1.0);
        }
        if self.studio.painter.is_none() {
            self.studio.painter = Painter::new(&self.s.device, &self.s.context).ok();
        }
        let Some(mut painter) = self.studio.painter.take() else { return };
        painter.arranging = true;
        self.g().clip(view);
        let mine: Vec<usize> = (0..self.state.cfg.layers.len())
            .filter(|i| self.state.cfg.layers[*i].screen == screen as u32 + 1 && self.state.cfg.layers[*i].on)
            .collect();
        let shown: Vec<&Layer> = mine.iter().map(|i| &self.state.cfg.layers[*i]).collect();
        if let Some(b) = &picture {
            painter.blur(view, &shown, b);
        }
        let hidden = &self.state.cfg.hidden;
        if hidden.is_empty() {
            self.studio.watcher = None;
        } else {
            if self.studio.watcher.as_ref().is_none_or(|w| w.0 != *hidden) {
                self.studio.watcher = Some((hidden.clone(), Watcher::new(hidden)));
            }
            let k = view.w / (rect.right - rect.left).max(1) as f32;
            for b in self.studio.watcher.iter_mut().flat_map(|w| w.1.look()) {
                let (x, y) = ((b[0] - rect.left) as f32 * k, (b[1] - rect.top) as f32 * k);
                let r = Rect::new(view.x + x, view.y + y, (b[2] - b[0]) as f32 * k, (b[3] - b[1]) as f32 * k).both(view);
                if r.w > 0.0 && r.h > 0.0 {
                    painter.cover(r);
                }
            }
        }
        let boxes = painter.draw(view, &shown);
        self.studio.painter = Some(painter);
        self.g().unclip();
        self.g().frame(view, 0.0, 1.0, self.th.line);
        let ground = self.hit(id("board", 0), view);
        self.cursor = if ground.hover { IDC_ARROW } else { self.cursor };
        let empty = mine.is_empty();
        let boxes: Vec<(usize, Rect)> = mine.into_iter().zip(boxes).collect();
        let (mut layers, mut chosen) = (std::mem::take(&mut self.state.cfg.layers), self.studio.chosen);
        let done = self.arrange(view, &mut layers, &boxes, &mut chosen);
        if ground.held && self.input.pressed && self.grip.is_none() {
            // Beside all of them, and beside the handles, which reach out a little.
            chosen = None;
        }
        (self.state.cfg.layers, self.studio.chosen) = (layers, chosen);
        if done {
            self.save_layers();
        }
        if empty {
            let w = 420f32.min(view.w - 20.0);
            let tag = Rect::new(view.x + (view.w - w) / 2.0, view.foot() - 58.0, w, 40.0);
            self.g().fill(tag, 20.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.72 });
            self.g().text(tag, lang::tr("الشاشة فاضية. أضف لها من الأزرار اللي تحت."), BODY, Side::Center, self.th.white);
        }
    }

    /// Lets the mouse move, stretch and choose layers that were drawn at these places. True when it
    /// has let go of one that changed.
    pub fn arrange(&mut self, view: Rect, layers: &mut [Layer], boxes: &[(usize, Rect)], chosen: &mut Option<usize>) -> bool {
        let th = self.th;
        self.boxes.clear();
        for (i, b) in boxes {
            let b = turned(*b, layers[*i].turn);
            self.boxes.insert(*i, (b.w / view.w, b.h / view.h));
        }
        let held = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        let mut done = false;
        let mut lit = None;
        let mut taken: Option<(usize, Rect, (f32, f32), bool)> = None;
        // The last one under the mouse is taken. The chosen one goes before larger ones that cover it, so
        // it can be moved below a blur, but leaves smaller ones on top of it within reach.
        let mut order: Vec<(usize, Rect)> = boxes.iter().filter(|b| !layers[b.0].locked).copied().collect();
        if let Some(at) = order.iter().position(|b| Some(b.0) == *chosen) {
            let me = order.remove(at);
            let mut above = order.split_off(at);
            order.extend(above.extract_if(.., |b| b.1.w * b.1.h >= me.1.w * me.1.h));
            order.push(me);
            order.append(&mut above);
        }
        for (i, b) in order {
            let h = self.hit(id("layer", i * 16), turned(b, layers[i].turn).both(view));
            if h.hover {
                (self.cursor, lit) = (IDC_SIZEALL, Some(i));
            }
            if h.held {
                taken = Some((i, b, (0.0, 0.0), self.input.pressed));
            }
        }
        let shown = view.pad(-9.0, -9.0);
        let mine = boxes.iter().find(|b| Some(b.0) == *chosen).copied();
        let mut handles = vec![];
        if let Some((i, b)) = mine.filter(|m| !layers[m.0].locked) {
            let (turn, sides) = (layers[i].turn, layers[i].free());
            for (k, at) in [(-1, -1), (1, -1), (1, 1), (-1, 1), (0, -1), (1, 0), (0, 1), (-1, 0)].into_iter().enumerate() {
                let at = (at.0 as f32, at.1 as f32);
                let (x, y) = spot(b, turn, at);
                if k >= 4 && !sides || !shown.has(x, y) {
                    continue;
                }
                let h = self.hit(id("layer", i * 16 + k + 1), Rect::new(x - 10.0, y - 10.0, 20.0, 20.0));
                if h.hover || h.held {
                    // Which way it goes, also when the layer is turned.
                    let way = (at.1.atan2(at.0).to_degrees() + turn).rem_euclid(180.0);
                    self.cursor = [IDC_SIZEWE, IDC_SIZENWSE, IDC_SIZENS, IDC_SIZENESW][(way / 45.0).round() as usize % 4];
                }
                if h.held {
                    taken = Some((i, b, at, self.input.pressed));
                }
                handles.push((x, y, h.hover || h.held, k >= 4));
            }
        }
        self.g().clip(shown);
        if let Some((i, area, at, pressed)) = taken {
            if pressed {
                *chosen = Some(i);
                self.grip = Some(Grip { x: self.input.x, y: self.input.y, was: layers[i].clone(), area, at });
            } else if let Some(g) = self.grip.clone().filter(|g| (g.x, g.y) != (self.input.x, self.input.y) || layers[i] != g.was) {
                // Edges and middles of the screen and of the other layers.
                let mut lines = [vec![view.x, view.x + view.w / 2.0, view.end()], vec![view.y, view.y + view.h / 2.0, view.foot()]];
                for (k, b) in boxes.iter().filter(|b| b.0 != i) {
                    let b = turned(*b, layers[*k].turn);
                    lines[0].extend([b.x, b.x + b.w / 2.0, b.end()]);
                    lines[1].extend([b.y, b.y + b.h / 2.0, b.foot()]);
                }
                if held(VK_CONTROL) {
                    lines = [vec![], vec![]];
                }
                let loose = held(VK_SHIFT) && g.was.free() || g.at.0 == 0.0 || g.at.1 == 0.0;
                let (new, touches) = dragged(&g, (self.input.x, self.input.y), view, &lines, loose);
                layers[i] = new;
                if let Some(x) = touches[0] {
                    self.g().fill(Rect::new(x - 0.5, view.y, 1.0, view.h), 0.0, th.accent);
                }
                if let Some(y) = touches[1] {
                    self.g().fill(Rect::new(view.x, y - 0.5, view.w, 1.0), 0.0, th.accent);
                }
                self.again = true;
            }
            if self.input.released {
                done = self.grip.take().is_some_and(|g| g.was != layers[i]);
            }
        }
        for (i, b) in boxes {
            let mine = *chosen == Some(*i);
            if !mine && lit != Some(*i) {
                continue;
            }
            let c = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|s| spot(*b, layers[*i].turn, s));
            let ink = if !mine { fade(th.white, 0.7) } else { th.accent };
            (0..4).for_each(|k| self.g().line(c[k].0, c[k].1, c[(k + 1) % 4].0, c[(k + 1) % 4].1, 2.0, ink));
        }
        for (x, y, lit, side) in handles {
            let size = if side { 4.5 } else { 6.0 } + lit as u8 as f32 * 1.5;
            self.g().circle(x, y, size + 1.5, th.ink);
            self.g().circle(x, y, size, if lit { th.white } else { th.accent });
        }
        self.g().unclip();
        done
    }

    fn layer_list(&mut self, side: &mut Rect, screen: usize) {
        let th = self.th;
        let mine: Vec<usize> = (0..self.state.cfg.layers.len()).filter(|i| self.state.cfg.layers[*i].screen == screen as u32 + 1).collect();
        if mine.is_empty() {
            return;
        }
        side.h = 1e5;
        let card = side.top(24.0 + mine.len() as f32 * 40.0);
        side.top(14.0);
        self.card(card);
        let mut c = card.pad(12.0, 12.0);
        let mut change = None;
        // The one on top comes first.
        for i in mine.into_iter().rev() {
            let l = self.state.cfg.layers[i].clone();
            let row = c.top(40.0).pad(0.0, 1.0);
            let h = self.hit(id("layer-row", i), row);
            let t = self.ease(id("layer-row", i), if self.studio.chosen == Some(i) { 1.0 } else { h.hover as u8 as f32 * 0.5 });
            self.g().fill(row, 10.0, fade(th.line, t));
            let mut line = row.pad(10.0, 0.0);
            let (icon, name) = face(l.kind);
            let ink = if l.on { th.text } else { th.muted };
            self.g().icon(line.right(20.0), icon, 16.0, ink);
            line.right(10.0);
            if self.toggle(id("layer-on", i), line.left(46.0), l.on) {
                change = Some((i, 0));
            }
            line.left(4.0);
            if self.button(id("layer-drop", i), line.left(30.0).middle(30.0, 30.0), Some(TRASH), "", Look::Quiet) {
                change = Some((i, 1));
            }
            if l.locked && self.button(id("layer-free", i), line.left(30.0).middle(30.0, 30.0), Some(LOCK), "", Look::Quiet) {
                change = Some((i, 2));
            }
            self.label(line, &title(&l, name), font(14.0).bold(), ink);
            if h.clicked && change.is_none() {
                self.studio.chosen = Some(i);
            }
        }
        match change {
            Some((i, 0)) => self.state.cfg.layers[i].on ^= true,
            Some((i, 1)) => return self.drop_layer(i),
            Some((i, _)) => self.state.cfg.layers[i].locked = false,
            None => return,
        }
        self.save_layers();
    }

    /// The settings of the chosen layer, and copying it to another screen.
    fn layer_side(&mut self, side: &mut Rect, screen: usize) {
        let Some(i) = self.studio.chosen else { return };
        let Some(old) = self.state.cfg.layers.get(i).cloned() else { return };
        if let Some((l, done)) = self.layer_card(side, i, &old, None) {
            self.state.cfg.layers[i] = l;
            self.again = true;
            if done {
                self.save_layers();
            }
        }
        let from = screen as u32 + 1;
        for to in (1..=self.state.screens.len() as u32).filter(|to| *to != from) {
            side.top(8.0);
            let full = self.state.cfg.layers.iter().filter(|l| l.screen == to).count() >= MOST_LAYERS;
            let name = say!("انسخ هذا بس للشاشة {to}", "Copy only this to screen {to}");
            if self.tool(id("copy-one", to as usize), side.top(42.0), COPY, &name, "", !full) {
                let new = moved(&[self.state.cfg.layers[i].clone()], from, to);
                self.state.cfg.layers.extend(new);
                self.save_layers();
                self.toast(say!("انتسخ للشاشة {to}.", "Copied to screen {to}."));
            }
        }
    }

    /// All settings of a layer. `i` tells it apart from others, and `least` is where its text may
    /// begin, if the card can be scrolled. Returns the changed layer, and whether the change is done.
    pub fn layer_card(&mut self, side: &mut Rect, i: usize, old: &Layer, least: Option<f32>) -> Option<(Layer, bool)> {
        let mut l = old.clone();
        side.h = 1e5;
        let tall = id("layer-card", 0);
        // As high as it was a moment ago; if that changes, the next picture has it right.
        let card = side.top(self.values.get(&tall).copied().unwrap_or(300.0));
        self.card(card);
        let mut c = Rect { h: 1e5, ..card.pad(16.0, 14.0) };
        // A slider that is moving saves when it is let go, everything else at once.
        let mut sliding = None;
        let words = matches!(l.kind, Kind::Text | Kind::Clock);
        // Texts are small in numbers and need the finest steps.
        let (low, high) = if words { (0.015, 0.2) } else { (0.03, 1.0) };
        if let Some(k) = self.choice(id("layer-tab", 0), c.top(40.0), &["الإعدادات", "الشكل والمكان"], Some(self.layer_tab))
        {
            self.layer_tab = k;
            self.forget_typing();
            self.again = true;
        }
        c.top(8.0);
        // The square makes room for the small sizes, which most are.
        let part = ((l.size - low) / (high - low)).clamp(0.0, 1.0).sqrt();
        if let Some(v) = self.slide(&mut c, "الحجم", id("layer-size", i), part, &mut sliding) {
            l.size = low + v * v * (high - low);
        }
        // Not for a blur, which would then show what it covers.
        if l.kind != Kind::Blur {
            let mut row = c.top(40.0);
            self.label(row.right(if lang::english() { 92.0 } else { 64.0 }), "الشفافية", BODY, self.th.text);
            let faded = 1.0 - l.alpha;
            self.g().text(row.left(40.0), &format!("{:.0}%", faded * 100.0), font(13.0), Side::Left, self.th.muted);
            if let Some((v, end)) = self.slider(id("layer-alpha", i), row.pad(9.0, 0.0), faded / 0.95) {
                l.alpha = 1.0 - (v * 95.0).round() / 100.0;
                sliding = Some(end);
            }
        }
        if self.layer_tab == 0 {
            self.layer_kind(&mut c, i, &mut l, &mut sliding, least);
        } else {
            self.layer_look(&mut c, i, &mut l, &mut sliding);
        }
        let high = c.y + 14.0 - card.y;
        if (high - card.h).abs() > 0.5 {
            self.values.insert(tall, high);
            self.again = true;
        }
        side.y = card.y + high;
        let changed = l != *old;
        (changed || sliding.is_some()).then(|| (l, sliding.unwrap_or(true)))
    }

    /// Where it is, and how it looks whatever it is.
    fn layer_look(&mut self, c: &mut Rect, i: usize, l: &mut Layer, sliding: &mut Option<bool>) {
        let th = self.th;
        c.top(6.0);
        let mut row = c.top(96.0);
        self.label(row.right(64.0), "المكان", BODY, th.text);
        let grid = row.right(132.0).pad(9.0, 0.0);
        self.g().fill(grid, 10.0, th.raised);
        // Like the screen itself: the first is above on the left.
        for k in 0..9 {
            let (x, y) = ((k % 3) as f32, (k / 3) as f32);
            let r = Rect::new(grid.x + x * grid.w / 3.0, grid.y + y * grid.h / 3.0, grid.w / 3.0, grid.h / 3.0);
            let h = self.hit(id("layer-place", k), r);
            self.g().circle(r.x + r.w / 2.0, r.y + r.h / 2.0, if h.hover { 8.0 } else { 5.0 }, if h.hover { th.accent } else { th.muted });
            if h.clicked && !l.locked {
                l.stand((x - 1.0, y - 1.0), self.boxes.get(&i).copied().unwrap_or((0.1, 0.1)));
            }
        }
        c.top(8.0);
        if l.kind != Kind::Blur
            && let Some(v) = self.slide(c, "الميلان", id("layer-turn", i), l.turn / 360.0 + 0.5, sliding)
        {
            // It holds on to the eighths of a full turn.
            let (turn, eighth) = ((v - 0.5) * 360.0, ((v - 0.5) * 8.0).round() * 45.0);
            l.turn = if (turn - eighth).abs() < 5.0 { eighth } else { turn.round() };
        }
        if !l.free() {
            return;
        }
        let round = l.round.unwrap_or(match (l.kind, l.style) {
            (Kind::Camera, 0) => 1.0,
            (Kind::Camera, _) => 0.18,
            _ => 0.0,
        });
        if let Some(v) = self.slide(c, "الزوايا", id("layer-round", i), round, sliding) {
            l.round = Some(v);
        }
        if l.kind != Kind::Blur
            && !(l.kind == Kind::Shape && l.style != HOLLOW)
            && let Some(v) = self.slide(c, "الإطار", id("layer-edge", i), l.edge, sliding)
        {
            l.edge = v;
        }
        c.top(6.0);
        let shapes = [("16:9", 16.0 / 9.0), ("4:3", 4.0 / 3.0), ("1:1", 1.0), ("9:16", 9.0 / 16.0)];
        let at = l.ratio.and_then(|r| shapes.iter().position(|s| (s.1 - r).abs() < 0.01));
        if let Some(k) = self.choice(id("layer-ratio", 0), c.top(40.0), &shapes.map(|s| s.0), at) {
            l.ratio = Some(shapes[k].1);
        }
        c.top(4.0);
        self.g().text(
            c.top(38.0),
            "أو مدّه من أطرافه على الشاشة. مع Shift تمدّه من الزاوية بحرية.",
            font(12.5).wrap(),
            Side::Right,
            th.muted,
        );
        c.top(4.0);
        if l.edge > 0.0 && matches!(l.kind, Kind::Image | Kind::Window) {
            self.inks(c, l, sliding);
        }
    }

    fn inks(&mut self, c: &mut Rect, l: &mut Layer, sliding: &mut Option<bool>) {
        let now = studio::colour(l.ink, &INKS);
        let mut new = self.swatches("layer-ink", c.top(44.0), &INKS, now);
        if self.picking("layer-ink")
            && let Some((colour, done)) = self.field("layer-ink", c.top(colours::FIELD), now)
        {
            (new, *sliding) = (Some(colour), Some(done));
        }
        if let Some(colour) = new {
            l.ink = studio::ink(colour, &INKS);
        }
    }

    /// What only this kind of layer has.
    fn layer_kind(&mut self, c: &mut Rect, i: usize, l: &mut Layer, sliding: &mut Option<bool>, least: Option<f32>) {
        let th = self.th;
        let own = l.kind == Kind::Figure && l.style >= OWN;
        if l.kind == Kind::Text {
            c.top(6.0);
            let words = c.top(76.0);
            c.top(6.0);
            self.g().fill(words, 12.0, th.field);
            self.g().frame(words, 12.0, 1.0, th.line);
            // Windows' own box is not cut off where the card is, nor under something above it.
            if !self.blocked
                && least.is_none_or(|y| words.y >= y)
                && let (Some(t), _) = self.typing(id("layer-text", i), words.pad(11.0, 8.0), &l.text, 15.0, true)
            {
                l.text = t.chars().take(400).collect();
            }
        }
        let look = if l.kind == Kind::Clock { l.style % 3 } else { l.style };
        let options: (&[&str], &'static str) = match l.kind {
            Kind::Camera => (&["دائرة", "عريضة", "مربع"], "camera-shape"),
            Kind::Text | Kind::Clock => (&["بحدود", "بخلفية", "سادة"], "text-look"),
            Kind::Keys => (&["كيبورد وماوس", "كيبورد", "ماوس", "آخر زر"], "which-keys"),
            Kind::Pad => (&["ABXY", "△○✕◻"], "which-pad"),
            Kind::Figure => (&["قطة", "دب", "أرنب", "روبوت", "ملفك"], "which-figure"),
            Kind::Music => (&["بطاقة", "شريط", "غلاف"], "song-look"),
            Kind::Shape => (&["مليان", "إطار بس"], "shape-look"),
            Kind::Image | Kind::Window | Kind::Blur => (&[], ""),
        };
        if l.kind == Kind::Keys {
            for half in 0..2u32 {
                c.top(8.0);
                let at = (l.style / 2 == half).then_some(l.style as usize % 2);
                if let Some(k) = self.choice(id("which-keys", half as usize), c.top(42.0), &options.0[half as usize * 2..][..2], at) {
                    l.style = half * 2 + k as u32;
                }
            }
            c.top(8.0);
            if l.style == LATEST {
                self.g().text(c.top(56.0), "انتبه: يبين كل زر تضغطه، حتى وأنت تكتب كلمة السر.", SMALL.wrap(), Side::Right, th.muted);
            }
        } else if !options.0.is_empty() {
            c.top(8.0);
            let at = (look as usize).min(options.0.len() - 1);
            if let Some(k) = self.choice(id(options.1, 0), c.top(42.0), options.0, Some(at)) {
                l.style = l.style - look + k as u32;
                if l.kind == Kind::Camera {
                    (l.ratio, l.round) = (None, None);
                }
                if l.kind == Kind::Shape {
                    l.edge = l.edge.max(0.3);
                }
                if l.kind == Kind::Figure && l.style >= OWN {
                    (l.style, l.motion, l.speed) = (OWN, 0, 0.5);
                    if l.text.is_empty() {
                        self.send("model");
                    }
                }
            }
            c.top(10.0);
        }
        match l.kind {
            Kind::Text => {
                if let Some(k) =
                    self.choice(id("text-moves", 0), c.top(42.0), &["ثابت", "يسار", "يمين", "نبض", "كتابة"], Some(l.motion as usize))
                {
                    l.motion = k as u32;
                }
                c.top(8.0);
                if l.motion != STILL
                    && let Some(v) = self.slide(c, "السرعة", id("text-speed", i), l.speed, sliding)
                {
                    l.speed = v;
                }
            }
            Kind::Clock => {
                if let Some(k) =
                    self.choice(id("clock-shows", 0), c.top(42.0), &["الساعة", "مع الثواني", "مع التاريخ"], Some(l.style as usize / 3))
                {
                    l.style = k as u32 * 3 + look;
                }
                c.top(8.0);
            }
            Kind::Camera => {
                let mut row = c.top(44.0);
                self.label(row.right(180.0), "اعكسها مثل المرايا", BODY, th.text);
                if self.toggle(id("camera-mirror", 0), row.left(46.0), l.mirror) {
                    l.mirror ^= true;
                }
                // A finished clip has the pictures of the camera it was made with.
                if self.page == Page::Studio {
                    if self.studio.cameras.is_empty() {
                        self.studio.cameras = camera::names();
                    }
                    // One button that walks through the cameras there are.
                    let list = self.studio.cameras.clone();
                    let at = list.iter().position(|n| *n == l.text).unwrap_or(0);
                    let name = list.get(at).map_or("ما فيه كاميرا", String::as_str);
                    if self.button(id("camera-next", 0), c.top(50.0).pad(0.0, 4.0), Some(CAMERA), name, Look::Plain) {
                        self.studio.cameras = camera::names();
                        l.text = list.get((at + 1) % list.len().max(1)).cloned().unwrap_or_default();
                    }
                }
            }
            Kind::Image => {
                if self.button(id("other-picture", 0), c.top(48.0).pad(0.0, 4.0), Some(PICTURE), "اختر صورة ثانية", Look::Plain)
                {
                    self.send("picture");
                }
            }
            Kind::Window => self.pick_window(c, l),
            Kind::Blur => {
                if let Some(v) = self.slide(c, "القوة", id("blur-far", i), l.speed, sliding) {
                    l.speed = v;
                }
                let note = "يغطي مكانه من الشاشة دائمًا، وما ينشال بعد التسجيل. لإخفاء برنامج كامل استخدم \"برامج مخفية\" تحت.";
                self.g().text(c.top(64.0), note, font(12.5).wrap(), Side::Right, th.muted);
            }
            Kind::Figure if own => {
                let slot = if l.text.is_empty() { None } else { Some(model::open(&l.text)) };
                let name = std::path::Path::new(&l.text).file_stem().map(|n| n.to_string_lossy().into_owned());
                let name = name.unwrap_or_else(|| lang::tr("اختر ملف GLB أو VRM").into());
                if self.button(id("own-figure", 0), c.top(48.0).pad(0.0, 4.0), Some(FOLDER), &name, Look::Plain) {
                    self.send("model");
                }
                let note = match slot.as_ref().map(|s| s.get()) {
                    None => "سوّها في VRoid Studio أو Blender، أو نزّلها جاهزة.",
                    Some(None) => "يفتح الملف...",
                    Some(Some(Err(e))) => e,
                    Some(Some(Ok(_))) => "تطالع الماوس وتتكلم معك إذا فيها رأس وفم.",
                };
                self.g().text(c.top(26.0), note, SMALL, Side::Right, th.muted);
                if let Some(k) = self.choice(id("own-view", 0), c.top(42.0), &["كاملة", "نصها", "وجهها"], Some((l.style - OWN) as usize))
                {
                    l.style = OWN + k as u32;
                }
                c.top(6.0);
                if let Some(v) = self.slide(c, "اللفة", id("own-turn", i), l.speed, sliding) {
                    // It holds on to the front.
                    l.speed = if (v - 0.5).abs() < 0.03 { 0.5 } else { v };
                }
                let list: Vec<_> = slot.iter().flat_map(|s| s.get()).flatten().flat_map(|m| &m.motions).collect();
                let motions = list.len();
                if motions > 1 {
                    let at = (l.motion as usize).min(motions);
                    let name = match at {
                        0 => lang::tr("الحركة: تلقائي").to_string(),
                        n => say!("الحركة: {}", "Motion: {}", list[n - 1].name),
                    };
                    if self.button(id("own-motion", 0), c.top(48.0).pad(0.0, 4.0), Some(PLAY), &name, Look::Plain) {
                        l.motion = ((at + 1) % (motions + 1)) as u32;
                    }
                }
            }
            Kind::Pad => {
                // A finished clip has its own, whether or not one is connected now.
                if self.page == Page::Studio {
                    let note = match pad::now() {
                        Some(_) => "متصل. اضغط أي زر وشوفه يضوي.",
                        None => "وصّل يد Xbox أو PlayStation، بسلك أو بلوتوث.",
                    };
                    self.g().text(c.top(24.0), note, SMALL, Side::Right, th.muted);
                }
            }
            Kind::Music => {
                self.g().text(c.top(24.0), "تطلع بالتسجيل وقت ما الأغنية شغالة بس.", SMALL, Side::Right, th.muted);
            }
            _ => {}
        }
        if matches!(l.kind, Kind::Camera | Kind::Text | Kind::Clock | Kind::Shape | Kind::Keys | Kind::Pad)
            || l.kind == Kind::Figure && !own
        {
            self.inks(c, l, sliding);
        }
    }

    /// The other screens and the programs that are open, of which a layer shows one.
    fn pick_window(&mut self, c: &mut Rect, l: &mut Layer) {
        let th = self.th;
        let screens = (1..=self.state.screens.len()).filter(|n| *n as u32 != l.screen);
        let mut list: Vec<(String, String)> = screens.map(|n| (format!("{SCREEN}{n}"), screen_name(n - 1))).collect();
        list.extend(self.state.programs.iter().take(10).map(|p| (p.0.clone(), p.0.trim_end_matches(".exe").to_string())));
        if !l.text.is_empty() && !list.iter().any(|p| p.0 == l.text) {
            list.insert(0, (l.text.clone(), l.text.trim_end_matches(".exe").into()));
        }
        c.top(6.0);
        self.label(c.top(28.0), "وش يعرض؟ البرنامج لازم يكون مفتوح.", SMALL, th.muted);
        for (k, (name, shown)) in list.into_iter().enumerate() {
            let row = c.top(36.0).pad(0.0, 1.0);
            let h = self.hit(id("layer-window", k), row);
            let mine = l.text == name;
            self.g().fill(row, 9.0, if mine { th.accent } else { fade(th.line, h.hover as u8 as f32) });
            self.plain(|u| u.label(row.pad(12.0, 0.0), &shown, font(14.0).bold(), if mine { th.ink } else { th.text }));
            if h.clicked {
                // Its shape is that of the new one.
                (l.text, l.ratio) = (name, None);
            }
        }
        c.top(4.0);
    }

    /// A slider with its name. Sets `ended` while it moves: whether it was let go.
    fn slide(&mut self, c: &mut Rect, name: &str, id: u64, value: f32, ended: &mut Option<bool>) -> Option<f32> {
        let mut row = c.top(40.0);
        self.label(row.right(64.0), name, BODY, self.th.text);
        let (v, end) = self.slider(id, row.pad(9.0, 0.0), value)?;
        *ended = Some(end);
        Some(v)
    }
}

/// The next box in rows of buttons from the right, on a new line where there is no room.
fn flow(rows: &mut Rect, view: Rect, w: f32) -> Rect {
    if rows.w < w {
        (rows.x, rows.w, rows.y) = (view.x, view.w, rows.y + rows.h + 8.0);
    }
    let b = rows.right(w);
    rows.right(8.0);
    b
}

/// What a layer is called: what it shows, if that says more than its kind.
pub fn title(l: &Layer, kind: &str) -> String {
    let text = match l.kind {
        Kind::Text => l.text.lines().next().unwrap_or("").to_string(),
        Kind::Window => match l.text.strip_prefix(SCREEN).and_then(|n| n.parse::<usize>().ok()) {
            Some(n) => screen_name(n.max(1) - 1),
            None => l.text.trim_end_matches(".exe").into(),
        },
        Kind::Image => std::path::Path::new(&l.text).file_stem().map_or(String::new(), |n| n.to_string_lossy().into_owned()),
        _ => String::new(),
    };
    if text.trim().is_empty() { lang::tr(kind).into() } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Rect = Rect::new(100.0, 50.0, 1000.0, 500.0);

    fn grip(l: &Layer, at: (f32, f32)) -> Grip {
        // As large as it is drawn: half as high as wide.
        let w = l.size * VIEW.w;
        let area = Rect::new(VIEW.x + l.x * VIEW.w, VIEW.y + l.y * VIEW.h, 0.0, 0.0).middle(w, w / 2.0);
        Grip { x: 0.0, y: 0.0, was: l.clone(), area, at }
    }

    #[test]
    fn stretching_keeps_the_other_side() {
        let l = Layer { x: 0.5, y: 0.5, size: 0.2, ..Layer::new(1, Kind::Shape, "") };
        let none = [vec![], vec![]];
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        // From 200 x 100 to 300 x 150 at its corner; its upper left one was at 500, 250.
        let (new, _) = dragged(&grip(&l, (1.0, 1.0)), (100.0, 50.0), VIEW, &none, false);
        assert!(close(new.size, 0.3) && close(new.x, 0.55) && close(new.y, 0.55) && new.ratio.is_none());
        // Only wider, by its left side.
        let (new, _) = dragged(&grip(&l, (-1.0, 0.0)), (-100.0, 70.0), VIEW, &none, true);
        assert!(close(new.size, 0.3) && close(new.ratio.unwrap(), 3.0) && close(new.x, 0.45) && close(new.y, 0.5));
        // Turned by a quarter, its right side points down.
        let turned = Layer { turn: 90.0, ..l.clone() };
        let (new, _) = dragged(&grip(&turned, (1.0, 0.0)), (30.0, 100.0), VIEW, &none, true);
        assert!(close(new.size, 0.3) && close(new.x, 0.5) && close(new.y, 0.6));
        // Never inside out.
        let (new, _) = dragged(&grip(&l, (1.0, 1.0)), (-900.0, -900.0), VIEW, &none, false);
        assert!(close(new.size, 0.02) && new.x < 0.5);
    }

    #[test]
    fn layers_hold_on_to_lines() {
        let l = Layer { x: 0.5, y: 0.5, size: 0.2, ..Layer::new(1, Kind::Shape, "") };
        let lines = [vec![100.0, 1100.0], vec![50.0]];
        // Its left side is 4 away from the left edge, its upper one 20 away from the upper one.
        let (new, touches) = dragged(&grip(&l, (0.0, 0.0)), (-396.0, -180.0), VIEW, &lines, false);
        assert!((new.x - 0.1).abs() < 1e-3 && (new.y - 0.14).abs() < 1e-3);
        assert_eq!(touches, [Some(100.0), None]);
        let (new, touches) = dragged(&grip(&l, (1.0, 1.0)), (397.0, 180.0), VIEW, &lines, false);
        assert_eq!(touches, [Some(1100.0), None]);
        assert!((new.size - 0.6).abs() < 1e-3);
    }

    #[test]
    fn a_screen_can_be_copied() {
        let list = [Layer::new(1, Kind::Window, "screen:2"), Layer::new(2, Kind::Clock, ""), Layer::new(1, Kind::Text, "a")];
        let new = moved(&list, 1, 2);
        assert_eq!(new.iter().map(|l| (l.screen, l.text.as_str())).collect::<Vec<_>>(), [(2, "screen:1"), (2, "a")]);
    }
}
