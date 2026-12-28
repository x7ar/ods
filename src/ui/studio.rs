//! The page where cameras, texts, pictures, keys and figures are arranged on a screen. What is seen
//! here is drawn by the same code as in recordings.
use crate::lang;
use crate::studio::hide::Watcher;
use crate::studio::paint::{LATEST, Painter};
use crate::studio::{self, INKS, Kind, Layer, OWN, STILL, camera, model};
use crate::ui::gfx::*;
use crate::ui::pages::{FOLDER, PLAY, TRASH, screen_name};
use crate::ui::pictures::Pic;
use crate::ui::*;

const CAMERA: char = '\u{e722}';
const LETTERS: char = '\u{e8d2}';
const PICTURE: char = '\u{eb9f}';
const KEYS: char = '\u{e765}';
const FACE: char = '\u{e76e}';
const NOTE: char = '\u{ec4f}';
const MOST_LAYERS: usize = 8;

#[derive(Default)]
pub struct Studio {
    /// Which screen, counted from 0.
    screen: usize,
    chosen: Option<usize>,
    painter: Option<Painter>,
    watcher: Option<(Vec<String>, Watcher)>,
    /// The mouse and the layer when a drag began.
    grab: Option<(f32, f32, Layer)>,
    cameras: Vec<String>,
}

impl Studio {
    /// Whether it holds something that costs time while nobody looks.
    pub fn busy(&self) -> bool {
        self.painter.is_some()
    }
}

fn face(kind: Kind) -> (char, &'static str) {
    match kind {
        Kind::Camera => (CAMERA, "كاميرا"),
        Kind::Text => (LETTERS, "نص"),
        Kind::Image => (PICTURE, "صورة"),
        Kind::Keys => (KEYS, "كيبورد وماوس"),
        Kind::Figure => (FACE, "شخصية 3D"),
        Kind::Music => (NOTE, "أغنية Spotify"),
    }
}

impl Ui {
    fn save_layers(&self) {
        self.set("layers", studio::write(&self.state.cfg.layers));
    }

    /// The user has picked this file for the chosen layer, or for a new one.
    pub fn pictured(&mut self, kind: Kind, path: PathBuf) {
        let (text, screen) = (path.to_string_lossy().into_owned(), self.studio.screen as u32 + 1);
        let layers = &mut self.state.cfg.layers;
        let at = self.studio.chosen.filter(|i| layers.get(*i).is_some_and(|l| l.kind == kind)).unwrap_or_else(|| {
            layers.push(Layer::new(screen, kind, ""));
            layers.len() - 1
        });
        let l = &mut layers[at];
        l.text = text;
        if kind == Kind::Figure {
            (l.style, l.motion, l.speed) = (l.style.max(OWN), 0, 0.5);
        }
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
            let mut add = Rect { y: view.foot() + 14.0, h: 44.0, ..view };
            let full = u.state.cfg.layers.iter().filter(|l| l.screen == screen as u32 + 1).count() >= MOST_LAYERS;
            for (i, (kind, _)) in Kind::ALL.into_iter().enumerate() {
                let (icon, name) = face(kind);
                let w = u.fit(true, name);
                if add.w < w {
                    // A narrow window needs a second line.
                    (add.x, add.w, add.y) = (view.x, view.w, add.y + 52.0);
                }
                let b = add.right(w);
                add.right(8.0);
                if !u.tool(id("add-layer", i), b, icon, name, "", !full) {
                    continue;
                }
                if kind == Kind::Image {
                    u.studio.chosen = None;
                    u.send("picture");
                    continue;
                }
                let text = if kind == Kind::Text { lang::tr("اكتب هنا") } else { "" };
                u.state.cfg.layers.push(Layer::new(screen as u32 + 1, kind, text));
                u.studio.chosen = Some(u.state.cfg.layers.len() - 1);
                u.type_now = kind == Kind::Text;
                u.save_layers();
            }
            u.layer_list(&mut side, screen);
            u.layer_side(&mut side);
            col.top((add.foot() - col.y).max(side.y - col.y) + 26.0);

            u.label(col.top(34.0), "برامج مخفية", HEAD, th.text);
            u.label(col.top(26.0), "ما تظهر بأي تسجيل: مكانها يتغطى بلون غامق، حتى وأنت تحركها أو تبدل بين البرامج.", BODY, th.muted);
            col.top(10.0);
            let hidden = u.state.cfg.hidden.clone();
            u.programs_card(col, "hidden", &hidden, "اخفِ برنامج", "افتح البرنامج أول، وبيطلع لك هنا.");
        });
        let moving = self.state.cfg.layers.iter().any(|l| l.screen == screen as u32 + 1 && l.moves());
        let looking = unsafe { GetForegroundWindow() } == self.hwnd;
        unsafe { SetTimer(Some(self.hwnd), 3, if moving && looking { 33 } else { 500 }, None) };
    }

    /// The screen with its layers, which can be dragged.
    fn board(&mut self, view: Rect, screen: usize, rect: RECT) {
        let th = self.th;
        self.g().fill(view, 0.0, rgb(0));
        if let Some(b) = self.pics.get(&Pic::Screen(screen)).0 {
            self.g().stretch(view, &b, 1.0);
        }
        if self.studio.painter.is_none() {
            self.studio.painter = Painter::new(&self.s.device, &self.s.context).ok();
        }
        let Some(mut painter) = self.studio.painter.take() else { return };
        painter.arranging = true;
        self.g().clip(view);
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
        let mine: Vec<usize> = (0..self.state.cfg.layers.len())
            .filter(|i| self.state.cfg.layers[*i].screen == screen as u32 + 1 && self.state.cfg.layers[*i].on)
            .collect();
        let boxes = painter.draw(view, &mine.iter().map(|i| &self.state.cfg.layers[*i]).collect::<Vec<_>>());
        self.studio.painter = Some(painter);
        let ground = self.hit(id("board", 0), view);
        if ground.held && self.input.pressed {
            self.studio.chosen = None;
        }
        self.cursor = if ground.hover { IDC_ARROW } else { self.cursor };
        for (i, b) in mine.iter().copied().zip(boxes) {
            let body = self.hit(id("layer", i * 2), b.both(view));
            let corner = Rect::new(b.end() - 11.0, b.foot() - 11.0, 22.0, 22.0);
            let mine = self.studio.chosen == Some(i);
            let grip = if mine { self.hit(id("layer", i * 2 + 1), corner) } else { Hit::default() };
            if body.hover {
                self.cursor = IDC_SIZEALL;
            }
            if grip.hover || grip.held {
                self.cursor = IDC_SIZENWSE;
            }
            if (body.held || grip.held) && self.input.pressed {
                self.studio.chosen = Some(i);
                self.studio.grab = Some((self.input.x, self.input.y, self.state.cfg.layers[i].clone()));
            } else if (body.held || grip.held)
                && let Some((x, y, was)) = self.studio.grab.clone()
            {
                let (dx, dy) = ((self.input.x - x) / view.w, (self.input.y - y) / view.h);
                let l = &mut self.state.cfg.layers[i];
                if grip.held {
                    let (cx, cy) = (view.x + was.x * view.w, view.y + was.y * view.h);
                    let far = |x: f32, y: f32| ((x - cx).hypot(y - cy)).max(8.0);
                    l.size = (was.size * far(self.input.x, self.input.y) / far(x, y)).clamp(0.02, 0.9);
                } else {
                    // The middle and the thirds hold on to what comes near.
                    let snap = |v: f32| if (v - 0.5).abs() < 0.008 { 0.5 } else { v.clamp(0.0, 1.0) };
                    (l.x, l.y) = (snap(was.x + dx), snap(was.y + dy));
                    for (on, line) in [
                        (l.x == 0.5, Rect::new(view.x + view.w / 2.0 - 0.5, view.y, 1.0, view.h)),
                        (l.y == 0.5, Rect::new(view.x, view.y + view.h / 2.0 - 0.5, view.w, 1.0)),
                    ] {
                        if on {
                            self.g().fill(line, 0.0, th.accent);
                        }
                    }
                }
                self.again = true;
                if self.input.released {
                    self.studio.grab = None;
                    self.save_layers();
                }
            }
            if mine || body.hover {
                self.g().frame(b.pad(-3.0, -3.0), 6.0, 2.0, if mine { th.accent } else { fade(th.white, 0.7) });
            }
            if mine {
                self.g().circle(corner.x + 11.0, corner.y + 11.0, if grip.hover { 8.5 } else { 7.0 }, th.accent);
                self.g().circle(corner.x + 11.0, corner.y + 11.0, 3.0, th.ink);
            }
        }
        self.g().unclip();
        self.g().frame(view, 0.0, 1.0, th.line);
        if mine.is_empty() {
            let w = 420f32.min(view.w - 20.0);
            let tag = Rect::new(view.x + (view.w - w) / 2.0, view.foot() - 58.0, w, 40.0);
            self.g().fill(tag, 20.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.72 });
            self.g().text(tag, lang::tr("الشاشة فاضية. أضف لها من الأزرار اللي تحت."), BODY, Side::Center, th.white);
        }
    }

    fn layer_list(&mut self, side: &mut Rect, screen: usize) {
        let th = self.th;
        let mine: Vec<usize> = (0..self.state.cfg.layers.len()).filter(|i| self.state.cfg.layers[*i].screen == screen as u32 + 1).collect();
        if mine.is_empty() {
            return;
        }
        side.h = 1e5;
        let card = side.top(24.0 + mine.len() as f32 * 44.0);
        side.top(14.0);
        self.card(card);
        let mut c = card.pad(12.0, 12.0);
        let mut change = None;
        // The one on top comes first.
        for i in mine.into_iter().rev() {
            let l = self.state.cfg.layers[i].clone();
            let row = c.top(44.0).pad(0.0, 2.0);
            let h = self.hit(id("layer-row", i), row);
            let t = self.ease(id("layer-row", i), if self.studio.chosen == Some(i) { 1.0 } else { h.hover as u8 as f32 * 0.5 });
            self.g().fill(row, 10.0, fade(th.line, t));
            let mut line = row.pad(10.0, 0.0);
            let (icon, name) = face(l.kind);
            let ink = if l.on { th.text } else { th.muted };
            self.g().icon(line.right(20.0), icon, 16.0, ink);
            line.right(10.0);
            if self.toggle(id("layer-on", i), line.left(46.0), l.on) {
                change = Some((i, false));
            }
            line.left(4.0);
            if self.button(id("layer-drop", i), line.left(32.0).middle(30.0, 30.0), Some(TRASH), "", Look::Quiet) {
                change = Some((i, true));
            }
            let shown = l.text.lines().next().filter(|t| l.kind == Kind::Text && !t.trim().is_empty());
            self.label(line, shown.unwrap_or(name), font(14.0).bold(), ink);
            if h.clicked && change.is_none() {
                self.studio.chosen = Some(i);
            }
        }
        if let Some((i, gone)) = change {
            if gone {
                self.state.cfg.layers.remove(i);
                self.studio.chosen = None;
                self.forget_typing();
            } else {
                self.state.cfg.layers[i].on ^= true;
            }
            self.save_layers();
        }
    }

    /// The settings of the chosen layer.
    fn layer_side(&mut self, side: &mut Rect) {
        let Some(i) = self.studio.chosen else { return };
        let Some(old) = self.state.cfg.layers.get(i).cloned() else { return };
        let th = self.th;
        let mut l = old.clone();
        side.h = 1e5;
        let moves = l.kind == Kind::Text && l.motion != STILL;
        let own = l.kind == Kind::Figure && l.style >= OWN;
        let slot = if own && !l.text.is_empty() { Some(model::open(&l.text)) } else { None };
        let motions = slot.iter().flat_map(|s| s.get()).flatten().map(|m| m.motions.len()).sum::<usize>();
        let inks = matches!(l.kind, Kind::Camera | Kind::Text) || l.kind == Kind::Figure && !own;
        let tall = match l.kind {
            Kind::Camera => 60.0 + 44.0 + 50.0,
            Kind::Text => 88.0 + 60.0 + 60.0 + if moves { 40.0 } else { 0.0 },
            Kind::Image => 52.0,
            Kind::Keys => 108.0 + if l.style == LATEST { 62.0 } else { 0.0 },
            Kind::Figure if own => 60.0 + 46.0 + 116.0 + if motions > 1 { 52.0 } else { 0.0 },
            Kind::Figure => 60.0 + 46.0,
            Kind::Music => 60.0 + 24.0,
        };
        let card = side.top(28.0 + 40.0 + tall + if inks { 48.0 } else { 0.0 });
        self.card(card);
        let mut c = card.pad(16.0, 14.0);
        // A slider that is moving saves when it is let go, everything else at once.
        let mut sliding = None;
        // Texts are small in numbers and need the finest steps.
        let (low, high) = if l.kind == Kind::Text { (0.02, 0.2) } else { (0.05, 0.6) };
        if l.kind == Kind::Text {
            let words = c.top(76.0);
            c.top(12.0);
            self.g().fill(words, 12.0, th.field);
            self.g().frame(words, 12.0, 1.0, th.line);
            if let (Some(t), _) = self.typing(id("layer-text", i), words.pad(11.0, 8.0), &l.text, 15.0, true) {
                l.text = t.chars().take(400).collect();
            }
        }
        if let Some(v) = self.slide(&mut c, "الحجم", id("layer-size", i), (l.size - low) / (high - low), &mut sliding) {
            l.size = low + v * (high - low);
        }
        let options: (&[&str], &'static str) = match l.kind {
            Kind::Camera => (&["دائرة", "عريضة", "مربع"], "camera-shape"),
            Kind::Text => (&["بحدود", "بخلفية", "سادة"], "text-look"),
            Kind::Keys => (&["كيبورد وماوس", "كيبورد", "ماوس", "آخر زر"], "which-keys"),
            Kind::Figure => (&["قطة", "دب", "أرنب", "روبوت", "ملفك"], "which-figure"),
            Kind::Music => (&["بطاقة", "شريط", "غلاف"], "song-look"),
            Kind::Image => (&[], ""),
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
            let at = (l.style as usize).min(options.0.len() - 1);
            if let Some(k) = self.choice(id(options.1, 0), c.top(42.0), options.0, Some(at)) {
                l.style = k as u32;
                if l.kind == Kind::Figure && l.style == OWN {
                    (l.motion, l.speed) = (0, 0.5);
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
                c.top(18.0);
                if moves && let Some(v) = self.slide(&mut c, "السرعة", id("text-speed", i), l.speed, &mut sliding) {
                    l.speed = v;
                }
            }
            Kind::Camera => {
                let mut row = c.top(44.0);
                self.label(row.right(180.0), "اعكسها مثل المرايا", BODY, th.text);
                if self.toggle(id("camera-mirror", 0), row.left(46.0), l.mirror) {
                    l.mirror ^= true;
                }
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
            Kind::Image => {
                if self.button(id("other-picture", 0), c.top(48.0).pad(0.0, 4.0), Some(PICTURE), "اختر صورة ثانية", Look::Plain)
                {
                    self.send("picture");
                }
            }
            Kind::Figure if own => {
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
                if let Some(v) = self.slide(&mut c, "اللفة", id("own-turn", i), l.speed, &mut sliding) {
                    // It holds on to the front.
                    l.speed = if (v - 0.5).abs() < 0.03 { 0.5 } else { v };
                }
                if motions > 1 {
                    let list: Vec<_> = slot.iter().flat_map(|s| s.get()).flatten().flat_map(|m| &m.motions).collect();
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
            Kind::Music => {
                self.g().text(c.top(24.0), "تطلع بالتسجيل وقت ما الأغنية شغالة بس.", SMALL, Side::Right, th.muted);
            }
            _ => {}
        }
        if inks {
            let mut row = c.top(44.0);
            let step = row.w / INKS.len() as f32;
            for (k, ink) in INKS.iter().enumerate() {
                let r = row.right(step);
                let h = self.hit(id("layer-ink", k), r);
                let m = r.middle(24.0, 24.0);
                self.g().circle(m.x + 12.0, m.y + 12.0, if h.hover { 12.5 } else { 11.5 }, rgb(*ink));
                self.g().frame(m, 12.0, 1.0, th.line);
                if l.ink == k as u32 {
                    self.g().frame(r.middle(32.0, 32.0), 16.0, 2.5, th.text);
                }
                if h.clicked {
                    l.ink = k as u32;
                }
            }
        }
        let changed = l != old;
        if changed {
            self.state.cfg.layers[i] = l;
            self.again = true;
        }
        if sliding.unwrap_or(changed) {
            self.save_layers();
        }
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
