//! Plays a clip in the window, or on the whole screen. It is the editor's player with other buttons.
use crate::editor::page::arranged;
use crate::editor::player::Player;
use crate::studio::Layer;
use crate::studio::paint::Painter;
use crate::studio::tape::Tape;
use crate::ui::gfx::*;
use crate::ui::pages::{PLAY, clock};
use crate::ui::pictures::{Pic, halo};
use crate::ui::*;

const PAUSE: char = '\u{e769}';
const BACK: char = '\u{e72a}';
const PEN: char = '\u{e70f}';
const OUTSIDE: char = '\u{e8a7}';
const BEFORE: char = '\u{e892}';
const AFTER: char = '\u{e893}';
const BACKWARD: char = '\u{eb9e}';
const FORWARD: char = '\u{eb9d}';
pub const LOUD: char = '\u{e767}';
const MUTE: char = '\u{e74f}';
const BACKWARD_ONE: char = '\u{e76b}';
const FORWARD_ONE: char = '\u{e76c}';
const FULL: char = '\u{e740}';
const SMALL_AGAIN: char = '\u{e73f}';
/// How long the buttons stay over a full screen without the mouse.
const STAY: f32 = 2.2;

const TUNE: char = '\u{e9e9}';
/// What can be chosen in a click; the keys go through the same.
const SPEEDS: [f64; 7] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

/// How a clip is shown. The file stays as it is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tune {
    speed: f64,
    repeat: bool,
    /// Brightness, contrast and colour, from 0 to 1. The middle leaves the picture alone.
    picture: [f32; 3],
}

impl Tune {
    pub const PLAIN: Tune = Tune { speed: 1.0, repeat: false, picture: [0.5; 3] };

    /// What each colour becomes: a line for each of red, green, blue and opacity, and one that is added.
    fn matrix(&self) -> [[f32; 4]; 5] {
        let [light, contrast, colour] = self.picture;
        // Twice as strong at one end, and gone (colour) or half as strong (contrast) at the other.
        let (contrast, colour) = (4f32.powf(contrast - 0.5), colour * 2.0);
        let add = (light - 0.5) * 0.8 + 0.5 - 0.5 * contrast;
        let mut m = [[0.0; 4]; 5];
        for (from, share) in [0.2126, 0.7152, 0.0722].into_iter().enumerate() {
            for (to, cell) in m[from][..3].iter_mut().enumerate() {
                *cell = contrast * (share * (1.0 - colour) + if from == to { colour } else { 0.0 });
            }
        }
        m[3][3] = 1.0;
        m[4] = [add, add, add, 0.0];
        m
    }
}

pub struct Watch {
    pub name: String,
    pic: Pic,
    /// Width by height.
    ratio: f32,
    seconds: f64,
    /// How long one picture stays.
    frame: f64,
    player: Player,
    /// What was arranged for this clip, if it is not a part of the video.
    layers: Vec<Layer>,
    tape: Arc<Tape>,
    painter: Option<Painter>,
    /// Where one goes from here.
    back: Page,
    /// It was playing when the user took hold of the time.
    held: Option<bool>,
    mouse: (f32, f32),
    moved: Instant,
}

impl Watch {
    pub fn pause(&self) {
        self.player.pause();
    }

    fn seek(&self, t: f64) {
        self.player.seek(t.clamp(0.0, (self.seconds - 0.05).max(0.0)));
    }

    /// Goes on by this many pictures, or back.
    fn step(&self, by: f64) {
        self.player.pause();
        self.seek(self.player.time() + by * self.frame);
    }

    fn play(&self) {
        if self.player.playing() {
            return self.player.pause();
        }
        if self.player.time() >= self.seconds - 0.1 {
            self.player.seek(0.0);
        }
        self.player.play();
    }
}

/// Where a video of this shape goes in a room.
fn inside(room: Rect, ratio: f32) -> Rect {
    let w = room.w.min(room.h * ratio);
    room.middle(w, w / ratio)
}

/// The clip before (-1) or after (1) this one in a list.
fn beside(names: &[&str], name: &str, by: isize) -> Option<String> {
    let at = names.iter().position(|n| *n == name)?.checked_add_signed(by)?;
    names.get(at).map(|n| n.to_string())
}

fn speed_name(speed: f64) -> String {
    format!("{speed}x")
}

/// The next speed above (1) or below (-1) this one.
fn faster(speed: f64, by: isize) -> f64 {
    let at = SPEEDS.iter().position(|s| *s == speed).unwrap_or(3);
    SPEEDS[at.saturating_add_signed(by).min(SPEEDS.len() - 1)]
}

impl Ui {
    pub fn watch(&mut self, name: &str) {
        let Some(file) = recording(&self.state.cfg.folder, name) else { return self.toast("التسجيل مو موجود.") };
        let Some(info) = crate::record::mp4::info(&file).filter(|i| i.width > 0) else {
            // Something else may know what this is.
            return self.send(format!("open {name}"));
        };
        let back = match self.watch.take() {
            Some(w) => w.back,
            None => self.page,
        };
        let tape = Tape::load(&file).unwrap_or_default();
        let layers: Vec<Layer> = arranged(name, &info, &tape).into_iter().filter(|l| l.on).collect();
        // The first track is all of them together.
        let sounds = (0..info.sounds.len().min(1)).map(|i| (file.clone(), i)).collect();
        let player = Player::new(&file, sounds, &self.s.device, self.hwnd);
        player.parts(vec![(0.0, info.seconds)]);
        player.volumes(vec![self.loud()]);
        player.speed(self.tune.speed);
        player.repeat(self.tune.repeat);
        player.play();
        let bytes = file.metadata().map_or(0, |m| m.len());
        let painter = if layers.is_empty() { None } else { Painter::new(&self.s.device, &self.s.context).ok() };
        self.watch = Some(Watch {
            name: name.into(),
            pic: Pic::Clip(file, bytes),
            ratio: info.width as f32 / info.height.max(1) as f32,
            seconds: info.seconds,
            frame: 1.0 / info.fps.max(1) as f64,
            player,
            layers,
            tape,
            painter,
            back,
            held: None,
            mouse: (self.input.x, self.input.y),
            moved: Instant::now(),
        });
        self.go(Page::Watch);
    }

    /// How loud clips are, from 0 to 1.
    fn loud(&self) -> f32 {
        if self.quiet { 0.0 } else { self.volume }
    }

    fn set_volume(&mut self, w: &Watch, to: f32) {
        (self.volume, self.quiet) = (to.clamp(0.0, 1.0), false);
        w.player.volumes(vec![self.loud()]);
    }

    /// Fills the screen with the window, or puts it back. Not at once: Windows answers with messages
    /// that need the window's state, which is in use now.
    fn turn_full(&self) {
        let _ = unsafe { PostMessageW(Some(self.hwnd), WM_FULL, WPARAM(0), LPARAM(0)) };
    }

    pub fn watch_page(&mut self, bar: Rect, all: Rect) {
        let Some(mut w) = self.watch.take() else { return self.go(Page::Clips) };
        let whole = self.s.size();
        let full = self.full.is_some();
        if w.mouse != (self.input.x, self.input.y) || self.input.pressed || self.input.key.is_some() {
            (w.mouse, w.moved) = ((self.input.x, self.input.y), Instant::now());
        }
        // Somewhere else to go: another clip, the editor, or back.
        let mut to = self.watch_keys(&w);
        let mut room = all;
        let controls = if full { Rect { y: whole.foot() - 104.0, h: 104.0, ..whole } } else { room.bottom(104.0) };
        let view = if full { inside(whole, w.ratio) } else { inside(room.pad(24.0, 8.0), w.ratio) };
        self.plain(|u| u.screening(&mut w, view, full));

        let near = self.input.inside && controls.has(self.input.x, self.input.y);
        let shown = !full
            || !w.player.playing()
            || w.held.is_some()
            || self.open == id("watch-tune", 0)
            || near
            || w.moved.elapsed().as_secs_f32() < STAY;
        let there = self.ease(id("watch-shown", 0), shown as u8 as f32);
        if there > 0.01 {
            self.g().veil(there);
            to = self.watch_controls(&mut w, controls, full).or(to);
            if self.open == id("watch-tune", 0) {
                self.tuning(&w, controls);
            }
            self.g().unround();
        }
        self.no_cursor = full && !shown;
        if !full {
            to = self.watch_bar(&w, bar).or(to);
        }
        if w.player.playing() {
            // Between video frames the time still moves.
            unsafe { SetTimer(Some(self.hwnd), 3, 33, None) };
        } else if !w.layers.is_empty() {
            // A figure or a picture may still be opening its file.
            unsafe { SetTimer(Some(self.hwnd), 3, 500, None) };
        }
        let (name, back) = (w.name.clone(), w.back);
        self.watch = Some(w);
        match to {
            Some(To::Clip(name)) => self.watch(&name),
            Some(To::Editor) => {
                self.leave_watch();
                self.open_editor(&name);
            }
            Some(To::Outside) => {
                self.watch.iter().for_each(Watch::pause);
                self.send(format!("open {name}"));
            }
            Some(To::Back) => {
                self.leave_watch();
                self.go(back);
            }
            None => {}
        }
    }

    fn leave_watch(&mut self) {
        if self.full.is_some() {
            self.turn_full();
        }
        (self.watch, self.no_cursor) = (None, false);
        self.page = Page::Clips;
    }

    fn screening(&mut self, w: &mut Watch, view: Rect, full: bool) {
        // Until the video is open its small picture stands there.
        let (still, _) = self.pics.get(&w.pic);
        if !full && let Some(b) = self.pics.glow(&w.pic) {
            self.g().stretch(halo(view), &b, self.th.glow);
        }
        if full {
            let whole = self.s.size();
            self.g().fill(whole, 0.0, rgb(0));
        }
        let corner = if full { 0.0 } else { 14.0 };
        self.g().fill(view, corner, rgb(0));
        if let Some(b) = w.player.frame().and_then(|t| self.s.video(&t).ok()).or(still) {
            let changed = self.tune.picture != Tune::PLAIN.picture;
            if !changed || self.s.coloured(view, corner, &b, &self.tune.matrix()).is_err() {
                self.g().image(view, corner, &b);
            }
        }
        if let Some(p) = &mut w.painter {
            p.tape = Some((w.tape.clone(), w.player.time()));
            self.g().clip(view);
            p.draw(view, &w.layers.iter().collect::<Vec<_>>());
            self.g().unclip();
        }
        let h = self.hit(id("watch", 0), if full { self.s.size() } else { view });
        self.cursor = if h.hover { IDC_ARROW } else { self.cursor };
        if h.held && self.input.pressed && self.input.double {
            // The first of the two clicks paused it.
            w.play();
            self.turn_full();
        } else if h.clicked && !self.input.double {
            w.play();
        }
        if h.hover && self.input.wheel != 0.0 {
            let to = self.loud() + self.input.wheel * 0.05;
            self.set_volume(w, to);
        }
    }

    fn watch_controls(&mut self, w: &mut Watch, r: Rect, full: bool) -> Option<To> {
        let th = self.th;
        let mut to = None;
        // Over a video the buttons are white, whatever the window is.
        if full {
            for i in 0..16 {
                let step = r.h * 1.5 / 16.0;
                let line = Rect { y: r.foot() - step * (16 - i) as f32, h: step + 0.5, ..r };
                self.g().fill(line, 0.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.8 * i as f32 / 16.0 });
            }
            (self.th.text, self.th.muted) = (th.white, rgb(0xc9ccd6));
            (self.th.raised, self.th.line) = (fade(th.white, 0.14), fade(th.white, 0.28));
        }
        let now = w.player.time().min(w.seconds);
        let mut c = r.pad(28.0, 0.0);
        // Time runs from the left, as in every player.
        let line = c.top(26.0);
        let h = self.hit(id("watch-time", 0), line);
        let at = ((self.input.x - line.x) / line.w).clamp(0.0, 1.0);
        if h.held {
            if self.input.pressed {
                w.held = Some(w.player.playing());
                w.player.pause();
            }
            let t = at as f64 * w.seconds;
            if (t - now).abs() > 0.02 {
                w.seek(t);
            }
        }
        if self.input.released && w.held.take() == Some(true) {
            w.player.play();
        }
        let thick = 5.0 + 3.0 * self.ease(id("watch-time", 0), (h.hover || h.held) as u8 as f32);
        let track = line.middle(line.w, thick);
        let done = (now / w.seconds.max(0.001)) as f32 * track.w;
        self.g().fill(track, thick / 2.0, self.th.line);
        self.g().fill(Rect { w: done, ..track }, thick / 2.0, th.accent);
        self.g().circle(track.x + done, track.y + thick / 2.0, thick * 0.6 + 4.0, th.accent);
        if h.hover && !h.held {
            let tag = Rect::new((self.input.x - 32.0).clamp(line.x, line.end() - 64.0), line.y - 26.0, 64.0, 26.0);
            self.g().fill(tag, 8.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.8 });
            self.g().text(tag, &clock((at as f64 * w.seconds) as i64), SMALL, Side::Center, th.white);
        }

        let mut row = c.top(64.0);
        let mut mid = row.middle(292.0, 46.0);
        row = row.middle(row.w, 40.0);
        let time = format!("{} / {}", clock(now as i64), clock(w.seconds.round() as i64));
        self.g().text(row.left(118.0), &time, font(15.0).bold(), Side::Left, self.th.text);
        let plain = self.tune == Tune::PLAIN;
        let name = if self.tune.speed == 1.0 { "تعديلات".into() } else { speed_name(self.tune.speed) };
        let look = if plain { Look::Plain } else { Look::Accent };
        if self.button(id("watch-tune", 1), row.left(self.fit(true, &name)), Some(TUNE), &name, look) {
            self.open = if self.open == 0 { id("watch-tune", 0) } else { 0 };
        }

        let names: Vec<&str> = self.state.clips.iter().map(|c| c.name.as_str()).collect();
        let beside = [-1, 1].map(|by| beside(&names, &w.name, by));
        let mut useful = |u: &mut Ui, k: usize, icon: char, r: Rect| {
            let other = beside[k].clone();
            if u.tool(id("watch-other", k), r, icon, "", "", other.is_some()) {
                to = other.map(To::Clip);
            }
        };
        useful(self, 0, BEFORE, mid.left(46.0));
        useful(self, 1, AFTER, mid.right(46.0));
        mid = mid.pad(12.0, 0.0);
        for (k, icon, by) in [(0, BACKWARD, -5.0), (1, FORWARD, 5.0)] {
            let b = if k == 0 { mid.left(46.0) } else { mid.right(46.0) };
            if self.button(id("watch-skip", k), b, Some(icon), "", Look::Quiet) {
                w.seek(now + by);
            }
        }
        let b = mid.middle(48.0, 48.0);
        let h = self.hit(id("watch-play", 0), b);
        let t = self.ease(id("watch-play", 0), h.hover as u8 as f32);
        self.g().circle(b.x + 24.0, b.y + 24.0, 23.0 + t, blend(th.accent, th.white, t * 0.2));
        self.g().icon(b, if w.player.playing() { PAUSE } else { PLAY }, 19.0, th.ink);
        if h.clicked {
            w.play();
        }

        let name = if full { "صغّر" } else { "ملء الشاشة" };
        let wide = self.fit(true, name);
        if self.button(id("watch-full", 0), row.right(wide), Some(if full { SMALL_AGAIN } else { FULL }), name, Look::Plain) {
            self.turn_full();
        }
        row.right(16.0);
        if self.button(id("watch-quiet", 0), row.right(40.0), Some(if self.loud() > 0.0 { LOUD } else { MUTE }), "", Look::Quiet) {
            self.quiet ^= true;
            w.player.volumes(vec![self.loud()]);
        }
        row.right(8.0);
        let loud = self.loud();
        if let Some((v, _)) = self.slider(id("watch-volume", 0), row.right(100.0), loud) {
            self.set_volume(w, v);
        }
        self.th = th;
        to
    }

    fn set_speed(&mut self, w: &Watch, to: f64) {
        self.tune.speed = to;
        w.player.speed(to);
    }

    /// The panel over the buttons: how the clip is played and what the picture looks like.
    fn tuning(&mut self, w: &Watch, controls: Rect) {
        let th = self.th;
        let all = Rect::new(controls.x + 24.0, (controls.y - 366.0).max(4.0), 440.0, 362.0);
        // Clicks beside the controls must not reach the video.
        self.hit(id("watch-tune", 2), all);
        self.cursor = IDC_ARROW;
        // The panels of the pages can be seen through.
        self.g().fill(all, 18.0, th.bg);
        self.g().fill(all, 18.0, th.panel);
        self.g().frame(all, 18.0, 1.0, th.line);
        let mut c = all.pad(18.0, 14.0);
        let mut head = c.top(32.0);
        if self.tune != Tune::PLAIN
            && self.button(id("watch-tune", 3), head.left(self.fit(false, "رجّع الأصل")), None, "رجّع الأصل", Look::Quiet)
        {
            self.tune = Tune::PLAIN;
            w.player.speed(1.0);
            w.player.repeat(false);
        }
        self.label(head, "السرعة", font(15.0).bold(), th.text);
        c.top(6.0);
        // The slowest is on the left, as time runs from there.
        let names: Vec<String> = SPEEDS.iter().rev().map(|s| speed_name(*s)).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let now = SPEEDS.iter().rev().position(|s| *s == self.tune.speed);
        if let Some(i) = self.choice(id("watch-speed", 0), c.top(40.0), &names, now) {
            self.set_speed(w, SPEEDS[SPEEDS.len() - 1 - i]);
        }
        c.top(12.0);
        for (i, name) in ["الإضاءة", "التباين", "الألوان"].into_iter().enumerate() {
            let mut row = c.top(38.0);
            self.label(row.right(90.0), name, font(14.0).bold(), th.text);
            let value = self.tune.picture[i];
            let shown = format!("{:+.0}", (value - 0.5) * 200.0);
            self.g().text(row.left(46.0), if value == 0.5 { "0" } else { &shown }, SMALL, Side::Left, th.muted);
            if let Some((v, _)) = self.slider(id("watch-picture", i), row.pad(8.0, 0.0), value) {
                // Easy to put back into the middle.
                self.tune.picture[i] = if (v - 0.5).abs() < 0.025 { 0.5 } else { v };
            }
        }
        c.top(6.0);
        let mut row = c.top(40.0);
        if self.toggle(id("watch-repeat", 0), row.left(46.0), self.tune.repeat) {
            self.tune.repeat ^= true;
            w.player.repeat(self.tune.repeat);
        }
        self.label(row, "كرر المقطع", font(14.0).bold(), th.text);
        let mut row = c.top(40.0);
        for (i, icon, by) in [(0, BACKWARD_ONE, -1.0), (1, FORWARD_ONE, 1.0)] {
            if self.button(id("watch-step", i), row.left(46.0).middle(42.0, 34.0), Some(icon), "", Look::Plain) {
                w.step(by);
            }
            row.left(6.0);
        }
        self.label(row, "صورة صورة", font(14.0).bold(), th.text);
        self.label(c, "للمشاهدة بس، ما يغير الملف.", SMALL, th.muted);
    }

    fn watch_bar(&mut self, w: &Watch, mut bar: Rect) -> Option<To> {
        self.caption(&mut bar);
        bar.right(14.0);
        let mut bar = bar.middle(bar.w, 38.0);
        bar.left(16.0);
        let mut to = None;
        let label = "رجوع";
        if self.button(id("back", 0), bar.right(self.fit(true, label)), Some(BACK), label, Look::Plain) {
            to = Some(To::Back);
        }
        bar.right(16.0);
        let label = "عدّل";
        if self.button(id("watch-edit", 0), bar.left(self.fit(true, label)), Some(PEN), label, Look::Accent) {
            to = Some(To::Editor);
        }
        bar.left(8.0);
        let label = "افتحه ببرنامج ثاني";
        if self.button(id("watch-outside", 0), bar.left(self.fit(true, label)), Some(OUTSIDE), label, Look::Plain) {
            to = Some(To::Outside);
        }
        bar.left(16.0);
        self.plain(|u| u.label(bar, w.name.trim_end_matches(".mp4"), SMALL, u.th.muted));
        to
    }

    fn watch_keys(&mut self, w: &Watch) -> Option<To> {
        let key = self.input.key.map(VIRTUAL_KEY)?;
        let now = w.player.time();
        let mut to = None;
        match key {
            VK_SPACE | VK_K => w.play(),
            VK_LEFT | VK_J => w.seek(now - 5.0),
            VK_RIGHT | VK_L => w.seek(now + 5.0),
            VK_HOME => w.seek(0.0),
            VK_UP => self.set_volume(w, self.loud() + 0.1),
            VK_DOWN => self.set_volume(w, self.loud() - 0.1),
            VK_M => {
                self.quiet ^= true;
                w.player.volumes(vec![self.loud()]);
            }
            VK_OEM_COMMA => w.step(-1.0),
            VK_OEM_PERIOD => w.step(1.0),
            VK_OEM_MINUS | VK_SUBTRACT => self.set_speed(w, faster(self.tune.speed, -1)),
            VK_OEM_PLUS | VK_ADD => self.set_speed(w, faster(self.tune.speed, 1)),
            VK_F | VK_F11 => self.turn_full(),
            VK_ESCAPE if self.full.is_some() => self.turn_full(),
            VK_ESCAPE | VK_BACK => to = Some(To::Back),
            VK_E => to = Some(To::Editor),
            _ => return None,
        }
        (self.input.key, self.again) = (None, true);
        to
    }
}

enum To {
    Clip(String),
    Editor,
    Outside,
    Back,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_and_speeds_can_be_changed() {
        let paint = |picture, c: [f32; 3]| {
            let m = Tune { picture, ..Tune::PLAIN }.matrix();
            [0, 1, 2].map(|to| ((0..3).map(|from| c[from] * m[from][to]).sum::<f32>() + m[4][to]) * 100.0).map(|v| v.round())
        };
        let red = [0.8, 0.2, 0.2];
        assert_eq!(paint([0.5; 3], red), [80.0, 20.0, 20.0]);
        assert_eq!(paint([1.0, 0.5, 0.5], red), [120.0, 60.0, 60.0]);
        // The middle grey stays where it is, whatever the contrast.
        assert_eq!((paint([0.5, 1.0, 0.5], [0.5; 3]), paint([0.5, 1.0, 0.5], red)), ([50.0; 3], [110.0, -10.0, -10.0]));
        assert_eq!(paint([0.5, 0.5, 0.0], red), [33.0; 3]);
        assert_eq!([faster(1.0, 1), faster(1.0, -1), faster(2.0, 1), faster(0.25, -1)], [1.25, 0.75, 2.0, 0.25]);
    }

    #[test]
    fn neighbours_and_places() {
        let names = ["a", "b", "c"];
        assert_eq!([-1, 1].map(|by| beside(&names, "b", by)), [Some("a".into()), Some("c".into())]);
        assert_eq!([beside(&names, "a", -1), beside(&names, "c", 1), beside(&names, "x", 1)], [None, None, None]);
        let room = Rect::new(0.0, 0.0, 1600.0, 1600.0);
        let (wide, tall) = (inside(room, 16.0 / 9.0), inside(room, 9.0 / 16.0));
        assert!((wide.w, wide.h, wide.y) == (1600.0, 900.0, 350.0) && (tall.w, tall.h, tall.x) == (900.0, 1600.0, 350.0));
    }
}
