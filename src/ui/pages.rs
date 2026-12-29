//! What the window shows, page by page.
use crate::chime::{self, When};
use crate::config::{ACCENTS, Codec, Key, Replay};
use crate::record::{audio, card, codec};
use crate::ui::gfx::*;
use crate::ui::pictures::Pic;
use crate::ui::*;
use std::sync::atomic::Ordering::Relaxed;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

const SECOND: i64 = 10_000_000;
/// Backgrounds that are ready: the dark and the light window's own, and some more.
const BACKS: [u32; 6] = [0x0f1014, 0xeff0f4, 0x0e1626, 0x0d1a16, 0x1f0f18, 0x171226];
const HOME: char = '\u{e80f}';
const VIDEO: char = '\u{e714}';
pub const GAME: char = '\u{e7fc}';
const GEAR: char = '\u{e713}';
const LAYERS: char = '\u{e81e}';
pub const SAVE: char = '\u{e74e}';
pub const PLAY: char = '\u{f5b0}';
pub const FOLDER: char = '\u{e8b7}';
pub const TRASH: char = '\u{e74d}';
pub const EDIT: char = '\u{e70f}';
pub const PLUS: char = '\u{e710}';
const MINUS: char = '\u{e738}';
pub const CROSS: char = '\u{e711}';
const REWIND: char = '\u{e81c}';
const STOP: char = '\u{e71a}';
const LEVELS: char = '\u{e9e9}';
pub const MIC: char = '\u{e720}';
const CLOSE: char = '\u{e8bb}';
const MAXIMIZE: char = '\u{e922}';
const RESTORE: char = '\u{e923}';
const CHECK: char = '\u{e73e}';
const SELECT: char = '\u{e762}';
const COPY: char = '\u{e8c8}';
const MINIMIZE: char = '\u{e921}';

/// "آخر 5 دقايق" or "last 5 minutes", with the forms Arabic uses for one, two, few and many.
pub fn last(seconds: u32) -> String {
    let (m, s) = (seconds / 60, seconds % 60);
    if crate::lang::english() {
        return match (m, s) {
            (0, _) => format!("last {s} seconds"),
            (1, 0) => "last minute".into(),
            (_, 0) => format!("last {m} minutes"),
            (_, 30) => format!("last {m}.5 minutes"),
            _ => format!("last {m} min {s} s"),
        };
    }
    let minutes = match m {
        0 => return format!("آخر {s} ثانية"),
        1 => "آخر دقيقة".to_string(),
        2 => "آخر دقيقتين".to_string(),
        3..=10 => format!("آخر {m} دقايق"),
        _ => format!("آخر {m} دقيقة"),
    };
    match s {
        0 => minutes,
        30 => format!("{minutes} ونص"),
        _ => format!("{minutes} و{s} ثانية"),
    }
}

pub fn clock(seconds: i64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

pub fn size(bytes: u64) -> String {
    // The mark keeps the number before its unit inside Arabic text.
    let text = if bytes >= 1_000_000_000 { format!("{:.1} GB", bytes as f64 / 1e9) } else { format!("{} MB", (bytes / 1_000_000).max(1)) };
    format!("\u{200e}{text}")
}

pub fn screen_name(i: usize) -> String {
    say!("الشاشة {}", "Screen {}", i + 1)
}

/// "اليوم 9:05 م".
fn when(ms: u64) -> String {
    let ticks = (ms + 11_644_473_600_000) * 10_000;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut t) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&file, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut t);
    }
    let now = unsafe { GetLocalTime() };
    let day = if (t.wYear, t.wMonth, t.wDay) == (now.wYear, now.wMonth, now.wDay) {
        crate::lang::tr("اليوم").to_string()
    } else if t.wYear == now.wYear {
        format!("{}/{}", t.wDay, t.wMonth)
    } else {
        format!("{}/{}/{}", t.wDay, t.wMonth, t.wYear)
    };
    let hour = if t.wHour.is_multiple_of(12) { 12 } else { t.wHour % 12 };
    format!("{day} {hour}:{:02} {}", t.wMinute, crate::lang::tr(if t.wHour < 12 { "ص" } else { "م" }))
}

impl Ui {
    /// The three buttons every window has.
    pub fn caption(&mut self, bar: &mut Rect) {
        let th = self.th;
        let full = unsafe { IsZoomed(self.hwnd) }.as_bool();
        let all = [
            (CLOSE, SC_CLOSE),
            (if full { RESTORE } else { MAXIMIZE }, if full { SC_RESTORE } else { SC_MAXIMIZE }),
            (MINIMIZE, SC_MINIMIZE),
        ];
        for (i, (icon, command)) in all.into_iter().enumerate() {
            let r = Rect { h: 34.0, ..bar.right(46.0) };
            let h = self.hit(id("caption", i), r);
            if h.hover {
                self.g().fill(r, 0.0, if i == 0 { th.red } else { th.raised });
            }
            self.g().icon(r, icon, 10.0, if h.hover && i == 0 { th.white } else { th.text });
            if h.clicked {
                let _ = unsafe { PostMessageW(Some(self.hwnd), WM_SYSCOMMAND, WPARAM(command as usize), LPARAM(0)) };
            }
        }
        self.cursor = IDC_ARROW;
    }

    /// The strip at the top: the pages, and what is going on right now.
    pub fn bar(&mut self, mut r: Rect) {
        let th = self.th;
        self.caption(&mut r);
        r.right(18.0);
        let logo = r.right(34.0).middle(34.0, 34.0);
        if self.logo.is_none() {
            let mut pixels = pictures::logo(64);
            for p in pixels.as_chunks_mut::<4>().0 {
                let a = p[3] as u32;
                p[..3].iter_mut().for_each(|c| *c = (*c as u32 * a / 255) as u8);
            }
            self.logo = self.g().bitmap(64, 64, &pixels).ok();
        }
        if let Some(b) = &self.logo {
            self.g().stretch(logo, b, 1.0);
        }
        r.right(10.0);
        let name = font(17.0).heavy();
        let w = self.g().width("المسجل", name);
        self.label(r.right(w + 4.0), "المسجل", name, th.text);
        r.right(26.0);

        let recording = self.state.screens.iter().filter(|s| s.recording.is_some()).count();
        let kept = self.state.screens.iter().any(|s| s.kept.is_some());
        let (text, c) = match (recording, kept) {
            (0, true) => (say!("يحفظ {}", "Keeping the {}", last(self.state.cfg.replay_seconds)), th.accent),
            (0, false) => ("ما يصور شي".into(), th.muted),
            (1, _) => ("يسجل الآن".into(), th.red),
            _ => ("يسجل الشاشات".into(), th.red),
        };
        let pages = [
            (Page::Home, HOME, "الرئيسية"),
            (Page::Clips, VIDEO, "المقاطع"),
            (Page::Sounds, LEVELS, "الأصوات"),
            (Page::Studio, LAYERS, "الاستديو"),
            (Page::Games, GAME, "الألعاب"),
            (Page::Settings, GEAR, "الإعدادات"),
        ];
        r.left(16.0);
        // In a small window the pages need the room; the dot says the same.
        let tabs: f32 = pages.iter().map(|p| self.g().width(p.2, font(14.5).bold()) + 56.0).sum();
        let whole = self.g().width(&text, SMALL.bold()) + 46.0;
        let w = if whole + tabs > r.w { 32.0 } else { whole };
        let mut chip = r.left(w).middle(w, 32.0);
        self.g().fill(chip, 16.0, th.panel);
        let dot = chip.right(32.0);
        self.g().circle(dot.x + 15.0, dot.y + 16.0, 8.0, fade(c, 0.25));
        self.g().circle(dot.x + 15.0, dot.y + 16.0, 4.0, c);
        if w == whole {
            self.label(chip.pad(4.0, 0.0), &text, SMALL.bold(), th.text);
        }
        let mut row = r.middle(r.w, 38.0);
        let boxes = pages.map(|p| {
            let b = row.right(self.g().width(p.2, font(14.5).bold()) + 54.0);
            row.right(2.0);
            b
        });
        // The mark behind the open page slides over from the last one.
        if let Some(b) = pages.iter().position(|p| p.0 == self.page).map(|i| boxes[i]) {
            let (x, w) = (self.ease(id("mark", 0), b.x), self.ease(id("mark", 1), b.w));
            self.g().fill(Rect { x, w, ..b }, 12.0, th.raised);
        }
        for (i, (page, icon, name)) in pages.into_iter().enumerate() {
            let here = self.page == page;
            let h = self.hit(id("tab-page", i), boxes[i]);
            let t = self.ease(id("tab-page", i), (here || h.hover) as u8 as f32);
            let mut line = boxes[i].pad(14.0, 0.0);
            let ink = blend(th.muted, th.text, t);
            self.g().icon(line.right(18.0), icon, 15.5, if here && !th.light { th.accent } else { ink });
            line.right(8.0);
            self.label(line, name, font(14.5).bold(), ink);
            if h.clicked && !here {
                self.go(page);
            }
        }
    }

    /// Asks whether to update, above every page until it is answered.
    pub fn new_version(&mut self, all: &mut Rect) {
        let (th, version) = (self.th, self.state.update.clone().unwrap_or_default());
        let r = all.top(62.0).pad(32.0, 4.0);
        self.g().fill(r, 14.0, fade(th.accent, 0.16));
        let mut c = r.pad(18.0, 9.0);
        if self.state.updating {
            let percent = self.updating.unwrap_or(0);
            let text = if percent < 100 {
                say!("ينزل التحديث… {percent}%", "Downloading the update… {percent}%")
            } else {
                "يثبت التحديث، والبرنامج بيفتح لحاله.".into()
            };
            let bar = c.left(260.0).middle(260.0, 6.0);
            self.g().fill(bar, 3.0, th.line);
            self.g().fill(bar.pad(0.0, 0.0).right(bar.w * percent as f32 / 100.0), 3.0, th.accent);
            return self.label(c, &text, BODY.bold(), th.text);
        }
        let w = self.fit(false, "لا، شكرًا");
        if self.button(id("update-no", 0), c.left(w), None, "لا، شكرًا", Look::Quiet) {
            self.send("update no");
        }
        c.left(8.0);
        let w = self.fit(false, "حدّث الحين");
        if self.button(id("update-yes", 0), c.left(w), None, "حدّث الحين", Look::Accent) {
            self.updating = None;
            self.send("update yes");
        }
        c.left(12.0);
        let text = say!("نزلت نسخة جديدة {version}. تبي تحدّث؟", "Version {version} is out. Do you want to update?");
        self.label(c, &text, BODY.bold(), th.text);
    }

    /// A scrolling page. The content gets a comfortable width and slides in a little.
    pub fn scrolled(&mut self, name: &str, r: Rect, widest: f32, fill: impl FnOnce(&mut Ui, &mut Rect)) {
        let slide = 1.0 - self.ease(id("page", 0), 1.0);
        let inner = self.begin_scroll(id(name, 0), r);
        let w = (r.w - 64.0).min(widest);
        let mut col = Rect::new(r.x + (r.w - w) / 2.0, inner.y + 20.0 + slide * 14.0, w, 1e5);
        fill(self, &mut col);
        let end = col.y + 26.0;
        self.end_scroll(id(name, 0), r, end);
    }

    // ---- Home ----

    pub fn home(&mut self, r: Rect) {
        self.scrolled("home", r, 1360.0, |u, col| {
            u.hero(col);
            col.top(20.0);
            u.desk(col);
            u.newest(col, r);
        });
    }

    /// What is kept, and how much of it.
    fn hero(&mut self, col: &mut Rect) {
        let (th, cfg) = (self.th, self.state.cfg.clone());
        let on = self.state.screens.iter().any(|s| s.kept.is_some());
        let mut head = col.top(62.0);
        let mut tools = head.left(606f32.min(head.w * 0.62));
        self.length_row(&mut tools);
        self.label(head.top(38.0), &say!("{}", "The {}", last(cfg.replay_seconds)), font(30.0).heavy(), th.text);
        let note = match (on, cfg.replay) {
            (true, _) => "محفوظة دايم. صار شي حلو؟ احفظه بعد ما يصير.",
            (_, Replay::Games) if cfg.games.is_empty() => "يشتغل وقت الألعاب، وما أضفت لعبة للحين.",
            (_, Replay::Games) => "يشتغل لحاله أول ما تفتح لعبة من ألعابك.",
            _ => "الحفظ مطفي الحين.",
        };
        self.label(head, note, BODY, th.muted);
        if on {
            return;
        }
        col.top(14.0);
        let card = col.top(72.0);
        self.card(card);
        let mut c = card.pad(18.0, 13.0);
        let label = if cfg.replay == Replay::Games { "شغّله دايم" } else { "شغّل الحفظ" };
        let w = self.fit(true, label) + 30.0;
        if self.button(id("replay-on", 0), c.left(w), Some(REWIND), label, Look::Accent) {
            self.set("replay", "always");
            if cfg.replay_screens.is_empty() {
                self.set("replay_screens", "1");
            }
        }
        self.label(c, "شغّله، وأي وقت تضغط الزر ينحفظ لك اللي فات.", BODY, th.text);
    }

    /// Common lengths, and steps of half a minute for any other. Cut from the left.
    fn length_row(&mut self, row: &mut Rect) {
        let now = self.state.cfg.replay_seconds;
        let common = [(30, "30 ثانية"), (60, "دقيقة"), (120, "دقيقتين"), (300, "5 دقايق"), (600, "10 دقايق")];
        let at = common.iter().position(|c| c.0 == now);
        let mut row = row.middle(row.w, 40.0);
        let mut set = row.left(136.0);
        row.left(12.0);
        self.g().fill(set, 12.0, self.th.raised);
        let (more, less) = (set.right(38.0), set.left(38.0));
        if self.button(id("longer", 0), more, Some(PLUS), "", Look::Quiet) && now < 3600 {
            self.set("replay_seconds", (now / 30 * 30 + 30).min(3600));
        }
        if self.button(id("shorter", 0), less, Some(MINUS), "", Look::Quiet) && now > 30 {
            self.set("replay_seconds", (now.div_ceil(30) * 30 - 30).max(30));
        }
        self.g().text(set, &clock(now as i64), font(15.0).heavy(), Side::Center, self.th.text);
        if let Some(i) = self.choice(id("length", 0), row.left(row.w.min(460.0)), &common.map(|c| c.1), at) {
            self.set("replay_seconds", common[i].0);
        }
    }

    /// The screens side by side, as they stand on the desk.
    fn desk(&mut self, col: &mut Rect) {
        let mut order: Vec<_> = self.state.screens.iter().cloned().enumerate().collect();
        order.sort_by_key(|(_, s)| (s.rect.left, s.rect.top));
        let per_row = order.len().clamp(1, 2);
        for line in order.chunks(per_row) {
            let gap = 24.0;
            let w = ((col.w - gap * (per_row - 1) as f32) / per_row as f32).min(860.0);
            let ratio = |s: &ScreenState| (s.rect.bottom - s.rect.top) as f32 / (s.rect.right - s.rect.left).max(1) as f32;
            let tall = line.iter().map(|(_, s)| w * ratio(s)).fold(0.0, f32::max).min(480.0);
            let row = col.top(tall + 60.0);
            col.top(gap);
            let mut row = row.middle(w * line.len() as f32 + gap * (line.len() - 1) as f32, row.h);
            for (i, s) in line {
                let mut cell = row.left(w);
                row.left(gap);
                let glass = cell.top(tall);
                self.glass(*i, s, glass);
                cell.top(12.0);
                let on = s.recording.is_some();
                if s.kept.is_some() {
                    let save = cell.right((cell.w - 10.0) * 0.58);
                    cell.right(10.0);
                    if self.keyed(id("save", *i + 1), save, Some(SAVE), "احفظ اللي فات", s.save_key, Look::Accent) {
                        self.send(format!("save {i}"));
                    }
                }
                let (icon, text, look) = if on { (Some(STOP), "أوقف", Look::Danger) } else { (None, "سجّل", Look::Plain) };
                if self.keyed(id("record", *i), cell, icon, text, s.record_key, look) {
                    self.send(format!("toggle {i}"));
                }
            }
        }
        if self.state.screens.len() < 2 {
            return;
        }
        let mut row = col.top(40.0);
        let kept = self.state.screens.iter().filter(|s| s.kept.is_some()).count();
        if kept > 1 {
            let key = self.state.cfg.replay_key;
            let w = self.g().width("احفظ كل الشاشات", font(16.0).heavy()) + self.g().width(&key.shown(), font(12.5).bold()) + 90.0;
            if self.keyed(id("save", 0), row.right(w), Some(SAVE), "احفظ كل الشاشات", key, Look::Plain) {
                self.send("save");
            }
            row.right(8.0);
        }
        let idle: Vec<_> = (0..).zip(&self.state.screens).filter(|s| s.1.recording.is_none()).map(|s| s.0).collect();
        let label = if idle.is_empty() { "أوقف كل الشاشات" } else { "سجّل كل الشاشات" };
        let w = self.fit(false, label) + 6.0;
        if self.button(id("all", 0), row.right(w), None, label, Look::Quiet) {
            let which: Vec<usize> = if idle.is_empty() { (0..self.state.screens.len()).collect() } else { idle };
            which.iter().for_each(|i| self.send(format!("toggle {i}")));
        }
    }

    /// One screen as it looks now. Its last minutes run along the lower edge, from the right; the
    /// left end is this very moment.
    fn glass(&mut self, i: usize, s: &ScreenState, r: Rect) {
        let th = self.th;
        let dark = |a: f32| Color { r: 0.0, g: 0.0, b: 0.0, a };
        self.lights.push((Pic::Screen(i), r));
        self.g().fill(r, 18.0, th.panel);
        if let Some(b) = self.pics.get(&Pic::Screen(i)).0 {
            self.g().image(r, 18.0, &b);
        }
        self.g().round_clip(r, 18.0);
        let low = Rect { y: r.foot() - 110.0, h: 110.0, ..r };
        self.g().shade(low, 0.0, dark(0.0), dark(0.82));
        let mut c = Rect { y: r.foot() - 52.0, h: 40.0, ..r }.pad(18.0, 0.0);
        let name = screen_name(i);
        let f = font(18.0).heavy();
        let w = self.g().width(&name, f) + 10.0;
        self.label(c.right(w), &name, f, th.white);
        if s.primary {
            self.label(c.right(70.0), "الأساسية", SMALL, fade(th.white, 0.75));
        }
        if let Some(k) = &s.kept {
            let all = self.state.cfg.replay_seconds as i64 * SECOND;
            let have = k.time.load(Relaxed).min(all);
            let text = format!("{} / {}", clock(have / SECOND), clock(all / SECOND));
            self.g().text(c, &text, SMALL.bold(), Side::Left, th.white);
            let mut tape = Rect { y: r.foot() - 6.0, h: 6.0, ..r };
            self.g().fill(tape, 0.0, fade(th.white, 0.25));
            let shown = self.ease(id("tape", i), have as f32 / all as f32);
            self.g().fill(tape.right(r.w * shown), 0.0, th.accent);
        }
        self.g().unround();
        if s.recording.is_some() {
            self.g().frame(r, 18.0, 3.0, th.red);
        }
        let mut top = Rect { h: 34.0, y: r.y + 12.0, ..r }.pad(12.0, 0.0);
        if let Some(start) = s.recording {
            let text = clock((crate::record::audio::now() - start) / SECOND);
            let f = font(15.0).heavy();
            let mut tag = top.right(self.g().width(&text, f) + 44.0);
            self.g().fill(tag, 17.0, th.red);
            let dot = tag.right(28.0);
            self.g().circle(dot.x + 12.0, dot.y + 17.0, 4.5, th.white);
            tag.left(8.0);
            self.g().text(tag, &text, f, Side::Center, th.white);
        }
        // Whether this screen's last minutes are kept.
        let kept = self.state.cfg.replay_screens.contains(&(i as u32 + 1));
        let mut tag = top.left(self.g().width("آخر الدقايق", SMALL.bold()) + 74.0);
        self.g().fill(tag, 17.0, dark(0.62));
        if self.toggle(id("keep", i), tag.left(54.0), kept) {
            self.flip("replay_screens", &self.state.cfg.replay_screens.clone(), i);
        }
        tag.right(12.0);
        self.label(tag, "آخر الدقايق", SMALL.bold(), th.white);
    }

    /// The latest clips, so that what was just saved is right here.
    fn newest(&mut self, col: &mut Rect, view: Rect) {
        if self.state.clips.is_empty() {
            return;
        }
        col.top(24.0);
        let mut head = col.top(36.0);
        self.label(head.right(200.0), "آخر المقاطع", HEAD, self.th.text);
        let label = "كل المقاطع";
        if self.button(id("all-clips", 0), head.left(self.fit(false, label)), None, label, Look::Quiet) {
            self.go(Page::Clips);
        }
        col.top(10.0);
        self.clip_rows(col, view, &(0..self.state.clips.len().min(4)).collect::<Vec<_>>());
    }

    /// Adds or removes a screen in a setting that lists some.
    fn flip(&mut self, key: &str, list: &[u32], i: usize) {
        let n = i as u32 + 1;
        let mut next: Vec<u32> = list.iter().copied().filter(|s| *s != n).collect();
        if next.len() == list.len() {
            next.push(n);
        }
        next.sort();
        self.set(key, next.iter().map(u32::to_string).collect::<Vec<_>>().join(", "));
    }

    // ---- Clips ----

    pub fn clips(&mut self, r: Rect) {
        self.scrolled("clips", r, 1500.0, |u, col| {
            let th = u.th;
            let mut games: Vec<String> = vec![];
            for g in u.state.clips.iter().filter_map(|c| c.game.as_ref()) {
                if !games.contains(g) {
                    games.push(g.clone());
                }
            }
            u.of_game.take_if(|g| !games.contains(g));
            let shown: Vec<usize> = (0..u.state.clips.len())
                .filter(|i| u.of_game.is_none() || u.of_game == u.state.clips[*i].game)
                .filter(|i| match u.state.clips[*i].kind {
                    Kind::Replay => u.filter < 2,
                    Kind::Recording => u.filter.is_multiple_of(2),
                    Kind::Edited => u.filter.is_multiple_of(3),
                })
                .collect();
            let mut top = col.top(62.0);
            if u.selecting {
                u.marked_bar(top, &shown);
                col.top(20.0);
                return u.clip_rows(col, r, &shown);
            }
            u.clip_keys(&shown);
            let label = "تحديد";
            let wide = (580.0 + u.fit(true, label)).min(top.w - 262.0);
            let mut tools = top.left(wide).middle(wide, 40.0);
            if u.tool(id("select", 0), tools.left(u.fit(true, label)), SELECT, label, "", !shown.is_empty()) {
                (u.selecting, u.again) = (true, true);
            }
            tools.left(8.0);
            let label = "المجلد";
            if u.button(id("folder", 0), tools.left(u.fit(true, label)), Some(FOLDER), label, Look::Plain) {
                u.send("folder");
            }
            tools.left(12.0);
            let kinds = ["الكل", "آخر الدقايق", "تسجيلات", "معدّلة"];
            if let Some(i) = u.choice(id("filter", 0), tools.left(tools.w.min(440.0)), &kinds, Some(u.filter)) {
                u.filter = i;
            }
            u.label(top.top(38.0), "المقاطع", TITLE, th.text);
            let used: u64 = shown.iter().map(|i| u.state.clips[*i].size).sum();
            let mut space = if shown.is_empty() { String::new() } else { say!("حجمها {}. ", "They take {}. ", size(used)) };
            if let Some(f) = u.state.free {
                space += &say!("الباقي بالقرص {}", "{} free on the disk", size(f));
            }
            u.label(top, &space, SMALL, th.muted);
            if !games.is_empty() {
                col.top(12.0);
                let mut row = col.top(36.0);
                for (i, g) in [None].into_iter().chain(games.into_iter().map(Some)).enumerate() {
                    let text = g.as_deref().unwrap_or(crate::lang::tr("كل الألعاب"));
                    let w = u.fit(false, text).min(col.w);
                    if row.w < w {
                        col.top(8.0);
                        row = col.top(36.0);
                    }
                    let look = if u.of_game == g { Look::Accent } else { Look::Plain };
                    if u.button(id("of-game", i), row.right(w), None, text, look) {
                        u.of_game = g;
                        u.again = true;
                    }
                    row.right(8.0);
                }
            }
            col.top(20.0);
            if shown.is_empty() {
                let mut c = col.top(300.0);
                c.top(80.0);
                u.g().icon(c.top(50.0), VIDEO, 34.0, th.muted);
                u.g().text(c.top(36.0), "ما فيه مقاطع هنا للحين", font(18.0).bold(), Side::Center, th.text);
                let key = u.state.cfg.hotkeys.first().map(|k| k.shown()).filter(|k| !k.is_empty());
                let how =
                    key.map_or(crate::lang::tr("اضغط زر الحفظ في الرئيسية").into(), |k| say!("اضغط {k}", "Press {k}"));
                u.g().text(
                    c.top(28.0),
                    &say!("{how} وبينحفظ {}.", "{how} to save the {}.", last(u.state.cfg.replay_seconds)),
                    BODY,
                    Side::Center,
                    th.muted,
                );
                return;
            }
            u.clip_rows(col, r, &shown);
        });
    }

    pub fn stop_selecting(&mut self) {
        self.selecting = false;
        self.marked.clear();
    }

    fn mark(&mut self, name: &str) {
        (self.selecting, self.deleting, self.again) = (true, None, true);
        match self.marked.iter().position(|m| m == name) {
            Some(i) => _ = self.marked.remove(i),
            None => self.marked.push(name.into()),
        }
    }

    fn clip_keys(&mut self, shown: &[usize]) {
        let ctrl = self.input.ctrl;
        match self.input.key.map(VIRTUAL_KEY) {
            Some(VK_A) if ctrl => {
                self.marked = shown.iter().map(|i| self.state.clips[*i].name.clone()).collect();
                self.selecting = !shown.is_empty();
            }
            Some(VK_C) if ctrl && self.selecting => self.copy_marked(),
            Some(VK_DELETE) if !self.marked.is_empty() => self.deleting = Some(String::new()),
            Some(VK_ESCAPE) if self.selecting => self.stop_selecting(),
            _ => return,
        }
        (self.input.key, self.again) = (None, true);
    }

    fn copy_marked(&mut self) {
        let files: Vec<_> = self.marked.iter().map(|n| self.state.cfg.folder.join(n)).collect();
        if files.is_empty() {
            return;
        }
        match copy_files(&files) {
            Ok(()) => self.toast("انتسخت. الصقها وين ما تبي بـ Ctrl+V."),
            Err(e) => self.toast(say!("ما انتسخت: {e}", "They were not copied: {e}")),
        }
    }

    /// What can be done with the clips that are chosen.
    fn marked_bar(&mut self, mut top: Rect, shown: &[usize]) {
        let th = self.th;
        // Never something that cannot be seen here.
        let mine = |u: &Ui, i: &usize| u.marked.contains(&u.state.clips[*i].name);
        let chosen: Vec<usize> = shown.iter().copied().filter(|i| mine(self, i)).collect();
        self.marked = chosen.iter().map(|i| self.state.clips[*i].name.clone()).collect();
        self.clip_keys(shown);
        let (count, bytes) = (chosen.len(), chosen.iter().map(|i| self.state.clips[*i].size).sum());
        let mut tools = top.left((top.w - 190.0).min(640.0));
        tools = tools.middle(tools.w, 40.0);
        if count > 0 && self.deleting.is_some() {
            if self.button(
                id("sure-all", 0),
                tools.left(210.0),
                Some(TRASH),
                &say!("انقلها للسلة ({count})", "To the bin ({count})"),
                Look::Danger,
            ) {
                self.send(format!("delete {}", self.marked.join("/")));
                self.deleting = None;
                self.stop_selecting();
            }
            tools.left(8.0);
            if self.button(id("keep-all", 0), tools.left(80.0), None, "لا", Look::Plain) {
                self.deleting = None;
            }
        } else {
            let all = count == shown.len();
            let actions = [
                (CROSS, "خلاص", true),
                (TRASH, "احذف", count > 0),
                (COPY, "انسخها", count > 0),
                (CHECK, if all { "شيل التحديد" } else { "حدد الكل" }, true),
            ];
            for (k, (icon, name, useful)) in actions.into_iter().enumerate() {
                let b = tools.left(self.fit(true, name));
                tools.left(8.0);
                if !self.tool(id("marked", k), b, icon, name, "", useful) {
                    continue;
                }
                self.again = true;
                match k {
                    0 => self.stop_selecting(),
                    1 => self.deleting = Some(String::new()),
                    2 => self.copy_marked(),
                    _ if all => self.marked.clear(),
                    _ => self.marked = shown.iter().map(|i| self.state.clips[*i].name.clone()).collect(),
                }
            }
        }
        self.label(top.top(38.0), &say!("محدد {count}", "{count} selected"), TITLE, th.text);
        let note = if count == 0 {
            crate::lang::tr("اضغط على المقاطع اللي تبيها").to_string()
        } else {
            say!("حجمها {}", "They take {}", size(bytes))
        };
        self.label(top, &note, SMALL, th.muted);
    }

    fn clip_rows(&mut self, col: &mut Rect, view: Rect, shown: &[usize]) {
        let gap = 20.0;
        let n = ((col.w + gap) / (270.0 + gap)).floor().max(1.0);
        let w = (col.w - gap * (n - 1.0)) / n;
        for line in shown.chunks(n as usize) {
            let mut row = col.top(w * 9.0 / 16.0 + 52.0);
            col.top(gap);
            // Far outside the window nothing needs to be drawn or loaded.
            if row.foot() < view.y - 50.0 || row.y > view.foot() + 50.0 {
                continue;
            }
            for i in line {
                let cell = row.right(w);
                row.right(gap);
                self.clip_card(*i, cell);
            }
        }
    }

    fn clip_card(&mut self, i: usize, mut cell: Rect) {
        let th = self.th;
        let c = &self.state.clips[i];
        let (name, bytes, time, kind, screen, game) = (c.name.clone(), c.size, c.time, c.kind, c.screen, c.game.clone());
        let dark = |a: f32| Color { r: 0.0, g: 0.0, b: 0.0, a };
        let shot = cell.top(cell.w * 9.0 / 16.0);
        self.g().fill(shot, 14.0, th.panel);
        let (picture, seconds) = self.pics.get(&Pic::Clip(self.state.cfg.folder.join(&name), bytes));
        if let Some(b) = picture {
            self.g().image(shot, 14.0, &b);
        }
        let h = self.hit(id("shot", i), shot);
        let marked = self.selecting && self.marked.contains(&name);
        let t = self.ease(id("shot", i), (h.hover && !self.selecting) as u8 as f32);
        if t > 0.01 {
            self.g().fill(shot, 14.0, dark(0.38 * t));
            let m = shot.middle(54.0, 54.0);
            self.g().fill(m, 27.0, fade(th.white, t));
            self.g().icon(m, PLAY, 21.0, fade(rgb(0x111216), t));
        }
        let text = seconds.map_or(size(bytes), |s| format!("{}   {}", clock(s.round() as i64), size(bytes)));
        let w = self.g().width(&text, SMALL.bold()) + 18.0;
        let tag = Rect::new(shot.x + 8.0, shot.foot() - 34.0, w, 26.0);
        self.g().fill(tag, 8.0, dark(0.74));
        self.g().text(tag, &text, SMALL.bold(), Side::Center, th.white);
        if let Some(g) = game {
            let w = (self.g().width(&g, SMALL.bold()) + 18.0).min(shot.w - tag.w - 24.0);
            let tag = Rect::new(shot.end() - w - 8.0, tag.y, w, 26.0);
            self.g().fill(tag, 8.0, dark(0.74));
            self.g().text(tag.pad(8.0, 0.0), &g, SMALL.bold(), Side::Center, th.white);
        }
        if kind != Kind::Recording {
            let (text, back, ink) =
                if kind == Kind::Replay { ("آخر الدقايق", dark(0.74), th.white) } else { ("معدّل", th.accent, th.ink) };
            let w = self.g().width(text, SMALL.bold()) + 20.0;
            let tag = Rect::new(shot.end() - w - 8.0, shot.y + 8.0, w, 26.0);
            self.g().fill(tag, 8.0, back);
            self.g().text(tag, text, SMALL.bold(), Side::Center, ink);
        }
        if self.selecting {
            if !marked {
                self.g().fill(shot, 14.0, dark(if h.hover { 0.15 } else { 0.4 }));
            } else {
                self.g().frame(shot, 14.0, 3.5, th.accent);
            }
            let tick = Rect::new(shot.x + 10.0, shot.y + 10.0, 30.0, 30.0);
            self.g().fill(tick, 15.0, if marked { th.accent } else { dark(0.6) });
            self.g().frame(tick, 15.0, 2.0, if marked { th.accent } else { th.white });
            if marked {
                self.g().icon(tick, CHECK, 16.0, th.ink);
            }
        }
        if h.clicked {
            // With Ctrl as in Windows' own folders.
            if self.selecting || self.page == Page::Clips && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 {
                self.mark(&name);
            } else {
                self.watch(&name);
            }
        }
        cell.top(10.0);
        let mut row = cell.top(36.0);
        if self.selecting {
            return self.clip_words(row, &name, screen, time);
        }
        if self.deleting.as_deref() == Some(&name) {
            if self.button(id("sure", i), row.right(146.0), Some(TRASH), "انقله للسلة", Look::Danger) {
                self.deleting = None;
                self.send(format!("delete {name}"));
            }
            row.right(6.0);
            if self.button(id("keep-clip", i), row.right(66.0), None, "لا", Look::Plain) {
                self.deleting = None;
            }
            return;
        }
        if self.button(id("edit", i), row.left(84.0), Some(EDIT), "عدّل", Look::Plain) {
            self.open_editor(&name);
            return;
        }
        row.left(2.0);
        if self.button(id("where", i), row.left(32.0), Some(FOLDER), "", Look::Quiet) {
            self.send(format!("reveal {name}"));
        }
        if self.button(id("delete", i), row.left(32.0), Some(TRASH), "", Look::Quiet) {
            self.deleting = Some(name.clone());
        }
        row.left(6.0);
        self.clip_words(row, &name, screen, time);
    }

    fn clip_words(&self, row: Rect, name: &str, screen: Option<u32>, time: u64) {
        let th = self.th;
        let mut words = row.middle(row.w, 38.0);
        let (title, note) = match screen {
            Some(s) => (screen_name(s as usize - 1), when(time)),
            None => (name.trim_end_matches(".mp4").to_string(), when(time)),
        };
        self.label(words.top(20.0), &title, font(14.0).bold(), th.text);
        self.label(words, &note, font(12.5), th.muted);
    }

    // ---- Games ----

    pub fn games(&mut self, r: Rect) {
        self.scrolled("games", r, 860.0, |u, col| {
            let (th, cfg) = (u.th, u.state.cfg.clone());
            u.label(col.top(42.0), "ألعابك", TITLE, th.text);
            u.label(col.top(28.0), "أضف ألعابك مرة وحدة، والبرنامج يعرف متى تفتحها ومتى تقفلها.", BODY, th.muted);
            col.top(18.0);
            u.programs_card(col, "games", &cfg.games, "أضف لعبة", "افتح اللعبة أول، وبتطلع لك هنا.");
            col.top(18.0);
            let mut c = u.section(col, "وقت اللعب", 1);
            let mut row = u.row(&mut c, "آخر الدقايق وقت اللعب فقط", "يوقف الحفظ إذا ما فيه لعبة، ويرتاح الكرت.");
            if u.toggle(id("only-games", 0), row.left(46.0), cfg.replay == Replay::Games) {
                u.set("replay", if cfg.replay == Replay::Games { "always" } else { "games" });
            }
        });
    }

    fn screens_picker(&mut self, key: &'static str, mut row: Rect, on: &[u32]) {
        let th = self.th;
        for i in (0..self.state.screens.len()).rev() {
            let r = row.left(96.0).middle(96.0, 34.0);
            row.left(6.0);
            let chosen = on.contains(&(i as u32 + 1));
            let h = self.hit(id(key, i), r);
            let t = self.ease(id(key, i), chosen as u8 as f32);
            self.g().fill(r, 9.0, blend(if h.hover { th.line } else { th.raised }, th.accent, t));
            self.g().text(r, &screen_name(i), font(14.0).bold(), Side::Center, blend(th.text, th.ink, t));
            if h.clicked {
                self.flip(key, on, i);
            }
        }
    }

    /// A list of programs, with a picker of those open now.
    pub fn programs_card(&mut self, col: &mut Rect, key: &'static str, list: &[String], add: &str, hint: &str) {
        let th = self.th;
        let open = self.open == id(key, 0);
        let choices: Vec<_> =
            self.state.programs.iter().filter(|p| !list.iter().any(|l| l.eq_ignore_ascii_case(&p.0))).take(12).cloned().collect();
        let picker = if open { 36.0 + choices.len() as f32 * 42.0 } else { 0.0 };
        let gap = if list.is_empty() { 0.0 } else { 8.0 };
        let card = col.top(76.0 + gap + list.len() as f32 * 46.0 + picker);
        self.card(card);
        let mut c = card.pad(20.0, 18.0);
        let save = |u: &Ui, list: Vec<String>| u.set(key, list.join(" | "));
        for (i, exe) in list.iter().enumerate() {
            let mut row = c.top(46.0).pad(0.0, 3.0);
            self.g().fill(row, 12.0, th.raised);
            row = row.pad(14.0, 0.0);
            let live = self.state.game.as_ref() == Some(exe) && key == "games";
            if self.button(id("drop", i) ^ id(key, 1), row.left(34.0).middle(30.0, 30.0), Some(CROSS), "", Look::Quiet) {
                save(self, list.iter().filter(|e| *e != exe).cloned().collect());
            }
            if live {
                self.g().text(row.left(90.0), "شغالة الحين", SMALL.bold(), Side::Left, th.text);
            }
            self.label(row, exe.trim_end_matches(".exe"), font(14.5).bold(), th.text);
        }
        c.top(gap);
        let mut row = c.top(40.0);
        let text = if open { "إغلاق" } else { add };
        let w = self.fit(true, text);
        if self.button(id(key, 0), row.right(w), Some(if open { CROSS } else { PLUS }), text, Look::Plain) {
            self.open = if open { 0 } else { id(key, 0) };
            self.send("refresh");
        }
        if open {
            c.top(6.0);
            self.label(c.top(30.0), hint, SMALL, th.muted);
            for (i, (exe, title)) in choices.iter().enumerate() {
                let row = c.top(42.0);
                let h = self.hit(id("pick", i) ^ id(key, 2), row);
                if h.hover {
                    self.g().fill(row, 9.0, th.raised);
                }
                let mut line = row.pad(12.0, 0.0);
                self.g().text(line.left(170.0), exe, SMALL, Side::Left, th.muted);
                self.label(line, title, BODY, th.text);
                if h.clicked {
                    self.open = 0;
                    save(self, list.iter().chain([exe]).cloned().collect());
                }
            }
        }
    }

    // ---- Settings ----

    /// A card with a heading and room for this many rows.
    fn section(&mut self, col: &mut Rect, title: &str, rows: usize) -> Rect {
        let card = col.top(56.0 + rows as f32 * 66.0);
        self.card(card);
        let mut c = card.pad(22.0, 12.0);
        self.label(c.top(34.0), title, HEAD, self.th.text);
        c
    }

    /// One setting. Returns the room for its control, on the left.
    pub fn row(&mut self, c: &mut Rect, title: &str, note: &str) -> Rect {
        let mut row = c.top(66.0);
        self.g().line(row.x, row.y, row.end(), row.y, 1.0, self.th.line);
        let room = row.left((row.w * 0.52).min(400.0)).pad(0.0, 13.0);
        row.left(12.0);
        if note.is_empty() {
            self.label(row, title, BODY, self.th.text);
        } else {
            let mut row = row.middle(row.w, 46.0);
            self.label(row.top(25.0), title, BODY, self.th.text);
            self.label(row, note, SMALL, self.th.muted);
        }
        // Controls are cut from the left; toggles want exactly their own width.
        room
    }

    pub fn switch(&mut self, c: &mut Rect, key: &'static str, on: bool, title: &str, note: &str) {
        let mut row = self.row(c, title, note);
        if self.toggle(id(key, 0), row.left(46.0), on) {
            self.set(key, if on { "no" } else { "yes" });
        }
    }

    pub fn settings(&mut self, r: Rect) {
        self.scrolled("settings", r, 860.0, |u, col| {
            let (th, cfg) = (u.th, u.state.cfg.clone());
            let tabs = ["آخر الدقايق", "الفيديو", "الأزرار", "فوق اللعبة", "التنبيهات", "عام"];
            if let Some(i) = u.choice(id("tab", 0), col.top(46.0), &tabs, Some(u.tab)) {
                (u.tab, u.open) = (i, 0);
            }
            col.top(20.0);
            match u.tab {
                0 => {
                    let many = u.state.screens.len() > 1;
                    let mut c = u.section(col, "متى يحفظ", 1 + many as usize);
                    let mut row = u.row(&mut c, "التشغيل", "وقت الألعاب يعتمد على قائمة ألعابك.");
                    let modes = [Replay::Always, Replay::Games, Replay::Off];
                    let at = modes.iter().position(|m| *m == cfg.replay);
                    if let Some(i) = u.choice(id("replay", 0), row.left(300.0), &["دايم", "وقت الألعاب", "مطفي"], at) {
                        u.set("replay", ["always", "games", "off"][i]);
                    }
                    if many {
                        let row = u.row(&mut c, "الشاشات", "كل شاشة تنحفظ بملف لحالها.");
                        u.screens_picker("replay_screens", row, &cfg.replay_screens);
                    }
                    col.top(18.0);
                    let mut c = {
                        let card = col.top(116.0);
                        u.card(card);
                        card.pad(22.0, 12.0)
                    };
                    u.label(c.top(38.0), "كم يحفظ", HEAD, th.text);
                    c.top(4.0);
                    let mut row = c.top(44.0);
                    let mut row = row.right(604f32.min(row.w));
                    u.length_row(&mut row);
                    col.top(18.0);
                    let mut c = u.section(col, "وين ينحفظ المؤقت", 1);
                    let mut row = u.row(
                        &mut c,
                        "مكان الدقايق الأخيرة",
                        if cfg.replay_ram {
                            "الرام: ما يكتب على القرص، بس ياخذ من ذاكرة جهازك."
                        } else {
                            "القرص: ينكتب ويتمسح أول بأول، وما ياخذ رام."
                        },
                    );
                    if let Some(i) = u.choice(id("ram", 0), row.left(220.0), &["القرص", "الرام"], Some(cfg.replay_ram as usize)) {
                        u.set("replay_ram", ["no", "yes"][i]);
                    }
                    u.estimate(col);
                }
                1 => {
                    let n = u.state.screens.len().max(1);
                    let mut c = u.section(col, "السلاسة (إطار بالثانية)", n);
                    for i in 0..n {
                        let title = if u.state.screens.get(i).is_some_and(|s| s.primary) {
                            say!("{} (الأساسية)", "{} (main)", screen_name(i))
                        } else {
                            screen_name(i)
                        };
                        let mut row = u.row(&mut c, &title, if i == 0 { "60 أنعم لشاشة اللعبة، و30 يكفي لباقي الشاشات." } else { "" });
                        let rates = [30, 60, 120];
                        let at = rates.iter().position(|r| *r == cfg.screen_fps(i));
                        if let Some(k) = u.choice(id("fps", i), row.left(240.0), &["30", "60", "120"], at) {
                            let known = n.max(cfg.fps.len());
                            let list: Vec<_> = (0..known).map(|j| if j == i { rates[k] } else { cfg.screen_fps(j) }.to_string()).collect();
                            u.set("fps", list.join(", "));
                        }
                    }
                    col.top(18.0);
                    let mut c = u.section(col, "الصورة", 5);
                    let mut row = u.row(&mut c, "الترميز", "HEVC وAV1 ملفاتها أصغر، وH.264 يشتغل بكل مكان.");
                    let at = Codec::ALL.iter().position(|k| k.0 == cfg.codec);
                    if let Some(i) = u.choice(id("codec", 0), row.left(300.0), &["H.264", "HEVC", "AV1"], at) {
                        if codec::available(&cfg.card).contains(&Codec::ALL[i].0) {
                            u.set("codec", Codec::ALL[i].1);
                        } else {
                            u.toast("كرت الشاشة حقك ما يدعم هذا الترميز.");
                        }
                    }
                    let mut names = vec![String::new()];
                    names.extend(u.state.cards.iter().cloned());
                    if !names.contains(&cfg.card) {
                        // It was taken out of the computer; until it is back, any other records.
                        names.push(cfg.card.clone());
                    }
                    let shown: Vec<_> = names.iter().map(|n| if n.is_empty() { "تلقائي".into() } else { card::short(n) }).collect();
                    let shown: Vec<_> = shown.iter().map(String::as_str).collect();
                    let row = u.row(&mut c, "كرت الشاشة", "اللي يصوّر ويحفظ. الأخف غالبًا الكرت اللي شاشتك موصولة فيه.");
                    let room = Rect { w: (130.0 * names.len() as f32).min(row.w), ..row };
                    if let Some(i) = u.choice(id("card", 0), room, &shown, names.iter().position(|n| *n == cfg.card)) {
                        u.set("card", &names[i]);
                        u.toast("تغير كرت التصوير. آخر الدقايق يبدأ من جديد.");
                    }
                    let mut row = u.row(&mut c, "الوضوح", "أعلى يعني أوضح، وملف أكبر.");
                    u.g().text(row.left(40.0), &cfg.quality.to_string(), font(15.0).heavy(), Side::Left, th.text);
                    if let Some((v, done)) = u.slider(id("quality", 0), row.left(250.0), (cfg.quality as f32 - 40.0) / 50.0) {
                        let v = (40.0 + (v * 10.0).round() * 5.0) as u32;
                        u.state.cfg.quality = v;
                        if done {
                            u.set("quality", v);
                        }
                    }
                    let mut row = u.row(&mut c, "حجم الصورة", "الأصغر أخف ويصغّر الملف.");
                    let sizes = [0, 1440, 1080, 720];
                    let at = sizes.iter().position(|s| *s == cfg.height);
                    if let Some(i) = u.choice(id("height", 0), row.left(330.0), &["نفس الشاشة", "1440", "1080", "720"], at) {
                        u.set("height", sizes[i]);
                    }
                    u.switch(&mut c, "cursor", cfg.cursor, "صوّر مؤشر الماوس", "");
                    col.top(18.0);
                    let mut c = u.section(col, "الحفظ", 1);
                    let free = u.state.free.map(|f| say!("، الباقي {}", ", {} free", size(f))).unwrap_or_default();
                    let mut row = u.row(&mut c, "مكان المقاطع", &format!("\u{200e}{}\u{200e}{free}", cfg.folder.display()));
                    if u.button(id("pick", 0), row.left(120.0), Some(FOLDER), "غيّره", Look::Plain) {
                        u.send("pick");
                    }
                }
                2 => {
                    let n = u.state.screens.len();
                    let (keys, each) = u.all_keys();
                    let key_row = |u: &mut Ui, c: &mut Rect, title: &str, i: usize| {
                        let key = keys[i];
                        let taken = key != Key::NONE && u.state.taken.contains(&key);
                        let mut row = u.row(c, title, if taken { "محجوز من برنامج ثاني، اختر غيره." } else { "" });
                        let waiting = u.capturing == Some(i);
                        let text = match key {
                            _ if waiting => "اضغط الزر الجديد…".into(),
                            Key::NONE => "بدون".into(),
                            k => k.to_string(),
                        };
                        if u.button(id("key", i), row.left(190.0), None, &text, if waiting { Look::Accent } else { Look::Plain }) {
                            u.capturing = Some(i);
                            // Otherwise the program itself would react to the key.
                            u.send("keys off");
                        }
                    };
                    let mut c = u.section(col, &say!("احفظ {}", "Save the {}", last(cfg.replay_seconds)), n + 1);
                    for i in 0..n {
                        key_row(u, &mut c, &screen_name(i), i + 1);
                    }
                    key_row(u, &mut c, "كل الشاشات مرة وحدة", 0);
                    col.top(18.0);
                    let mut c = u.section(col, "ابدأ التسجيل ووقفه", n);
                    for i in 0..n {
                        key_row(u, &mut c, &screen_name(i), each + i + 1);
                    }
                    col.top(12.0);
                    u.label(
                        col.top(26.0),
                        "اضغط على الزر وبعدها اضغط الجديد، ومعه Ctrl أو Alt أو Shift إذا تبي. Esc يتراجع، وBackspace يشيل الزر.",
                        SMALL,
                        th.muted,
                    );
                }
                3 => u.over_game(col),
                4 => u.notices(col),
                _ => {
                    let mut c = u.section(col, "الشكل", 4 + 2 * (u.picking("accent") || u.picking("back")) as usize);
                    let mut row = u.row(&mut c, "اللغة", "");
                    if let Some(i) = u.choice(id("language", 0), row.left(220.0), &["العربية", "English"], Some(cfg.english as usize))
                    {
                        u.set("language", ["ar", "en"][i]);
                    }
                    let mut row = u.row(&mut c, "المظهر", "");
                    if let Some(i) =
                        u.choice(id("light", 0), row.left(220.0), &["داكن", "فاتح"], cfg.back.is_none().then_some(cfg.light as usize))
                    {
                        u.set("back", "-");
                        u.set("light", ["no", "yes"][i]);
                    }
                    let back = cfg.back.unwrap_or(BACKS[cfg.light as usize]);
                    for (key, title, ready, now) in
                        [("accent", "لون البرنامج", &ACCENTS[..], cfg.accent), ("back", "لون الخلفية", &BACKS[..], back)]
                    {
                        let row = u.row(&mut c, title, "").left(44.0 * (ready.len() + 1) as f32);
                        let mut new = u.swatches(key, row, ready, now).map(|c| (c, true));
                        if u.picking(key) {
                            let mut room = c.top(colours::FIELD);
                            new = u.field(key, room.left(420f32.min(room.w)), now).or(new);
                        }
                        let Some((colour, done)) = new else { continue };
                        // The whole window shows it while it is still being chosen.
                        u.again = true;
                        if key == "accent" {
                            u.state.cfg.accent = colour;
                        } else if let Some(i) = BACKS[..2].iter().position(|b| *b == colour).filter(|_| done) {
                            u.set("back", "-");
                            u.set("light", ["no", "yes"][i]);
                            continue;
                        } else {
                            u.state.cfg.back = Some(colour);
                        }
                        if done {
                            u.set(key, format!("#{colour:06x}"));
                        }
                    }
                    col.top(18.0);
                    let mut c = u.section(col, "التشغيل", 1);
                    u.switch(&mut c, "autostart", cfg.autostart, "افتح مع ويندوز", "يشتغل بهدوء جنب الساعة بدون هذي النافذة.");
                    col.top(18.0);
                    let mut c = u.section(col, "التحديث", 3);
                    let mut row = u.row(&mut c, "نسختك", &format!("\u{200e}{}", crate::update::VERSION));
                    let w = u.fit(false, "دوّر على تحديث");
                    if u.button(id("look", 0), row.left(w), None, "دوّر على تحديث", Look::Plain) {
                        u.send("update look");
                    }
                    u.switch(&mut c, "updates", cfg.updates, "دوّر لحاله مرة باليوم", "يسأل GitHub بس، وما يحدّث إلا إذا وافقت.");
                    let mut row = u.row(&mut c, "سجل البرنامج", "أرسله إذا صارت مشكلة. فيه أسماء البرامج والمقاطع.");
                    let w = u.fit(false, "ورّني الملف");
                    if u.button(id("log", 0), row.left(w), None, "ورّني الملف", Look::Plain) {
                        u.send("log");
                    }
                }
            }
        });
    }

    /// What is shown and heard when a clip is saved, and the user's own sounds.
    fn notices(&mut self, col: &mut Rect) {
        let (th, cfg) = (self.th, self.state.cfg.clone());
        let mut c = self.section(col, "الإشعار", 6);
        self.switch(&mut c, "notes", cfg.notes, "تنبيه إذا انحفظ مقطع", "يطلع ثواني، وما يظهر في الفيديو.");
        self.switch(&mut c, "notes_record", cfg.notes_record, "تنبيه إذا بدأ التسجيل أو وقف", "للتسجيل العادي، بنفس الشكل.");
        self.note_looks(&mut c, &cfg);
        let mut row = self.row(&mut c, "شكله وصوته", "يطلع لك الحين بدون ما ينحفظ شي.");
        if self.button(id("try", 0), row.left(120.0), Some(PLAY), "جرّبه", Look::Accent) {
            self.send("try");
        }
        col.top(18.0);
        let mut c = self.section(col, "الصوت", if cfg.sounds { 2 } else { 1 });
        self.switch(&mut c, "sounds", cfg.sounds, "أصوات التنبيه", "إذا بدأ التسجيل أو وقف أو انحفظ مقطع.");
        if !cfg.sounds {
            return;
        }
        let mut row = self.row(&mut c, "مستوى الصوت", "حرّكه وبتسمعه.");
        self.g().text(row.left(40.0), &cfg.sound_volume.to_string(), font(15.0).heavy(), Side::Left, th.text);
        if let Some((v, done)) = self.slider(id("sound_volume", 0), row.left(250.0), cfg.sound_volume as f32 / 100.0) {
            let v = (v * 20.0).round() as u32 * 5;
            self.state.cfg.sound_volume = v;
            if done {
                self.set("sound_volume", v);
            }
        }
        col.top(18.0);

        let own = self.state.sounds.clone();
        let card = col.top(148.0 + (own.len() + 2) as f32 * 52.0);
        self.card(card);
        let mut c = card.pad(22.0, 12.0);
        self.label(c.top(34.0), "الأصوات", HEAD, th.text);
        self.label(c.top(28.0), "اضغط متى تبي كل صوت يشتغل. أصواتك تقدر تغير أساميها وتحذفها.", SMALL, th.muted);
        c.top(6.0);
        for (i, name) in [chime::TROPHY, chime::SOFT].into_iter().chain(own.iter().map(String::as_str)).enumerate() {
            self.sound(c.top(52.0), i, name);
        }
        c.top(10.0);
        let w = self.fit(true, "ارفع صوت من جهازك");
        if self.button(id("add-sound", 0), c.top(40.0).right(w), Some(PLUS), "ارفع صوت من جهازك", Look::Plain) {
            self.send("sound");
        }
    }

    /// What notes look like, as they are, and where they come.
    fn note_looks(&mut self, c: &mut Rect, cfg: &Config) {
        let th = self.th;
        let now = (cfg.accent, cfg.english);
        if self.looks.as_ref().is_none_or(|l| l.0 != now) {
            let what = say!("الشاشة 1 · {}", "Screen 1 · {}", last(cfg.replay_seconds));
            let one = |look: usize| {
                let note = note::Note { title: note::SAVED, what: what.clone(), look, accent: th.accent };
                note.picture(1.0).and_then(|(w, h, pixels)| self.g().bitmap(w, h, &pixels))
            };
            let made: Vec<_> = (0..note::LOOKS.len()).filter_map(|i| one(i).ok()).collect();
            self.looks = Some((now, made));
        }
        let mut row = c.top(132.0);
        self.g().line(row.x, row.y, row.end(), row.y, 1.0, th.line);
        self.label(row.top(34.0), "شكله", BODY, th.text);
        let w = (row.w + 10.0) / note::LOOKS.len() as f32;
        for (i, (name, size)) in note::LOOKS.into_iter().enumerate() {
            let mut cell = row.right(w - 10.0);
            row.right(10.0);
            cell.h = 90.0;
            let h = self.hit(id("note-look", i), cell);
            let mine = cfg.note_look as usize == i;
            self.g().fill(cell, 11.0, if h.hover { th.line } else { th.raised });
            if mine {
                self.g().frame(cell, 11.0, 2.5, th.accent);
            }
            let ink = if mine { th.text } else { th.muted };
            self.g().text(cell.bottom(30.0), name, SMALL.bold(), Side::Center, ink);
            // The widest one tells how much smaller all of them are here.
            let k = (cell.w - 16.0) / 372.0;
            if let Some(b) = self.looks.as_ref().and_then(|l| l.1.get(i)) {
                self.g().stretch(cell.middle(size.0 * k, size.1 * k), b, 1.0);
            }
            if h.clicked {
                self.set("note_look", i);
            }
        }
        let mut row = self.row(c, "مكان الإشعار", "على الشاشة الأساسية.");
        let names = note::PLACES.map(|p| p.0);
        let full = row.w;
        row = Rect { x: row.x, w: (c.w * 0.72).max(full), y: row.y - 1.0, h: 42.0 };
        if let Some(i) = self.choice(id("note-place", 0), row, &names, Some(cfg.note_place as usize)) {
            self.set("note_place", i);
        }
    }

    /// One sound: hear it, choose when it plays, and change it if it is the user's.
    fn sound(&mut self, row: Rect, i: usize, name: &str) {
        let (th, cfg, mine) = (self.th, self.state.cfg.clone(), i >= 2);
        self.g().line(row.x, row.y, row.end(), row.y, 1.0, th.line);
        let mut row = row.pad(0.0, 8.0);
        let uses = [
            ("sound_stop", "النهاية", &cfg.sound_stop, When::Stop),
            ("sound_start", "البداية", &cfg.sound_start, When::Start),
            ("sound_saved", "انحفظ مقطع", &cfg.sound_saved, When::Saved),
        ];
        for (k, (key, title, now, _)) in uses.iter().enumerate() {
            let r = row.left([84.0, 84.0, 112.0][k]);
            row.left(6.0);
            let on = *now == name;
            let h = self.hit(id("use", i * 4 + k), r);
            let t = self.ease(id("use", i * 4 + k), on as u8 as f32);
            self.g().fill(r, 9.0, blend(if h.hover { th.line } else { th.raised }, th.accent, t));
            self.g().text(r, title, font(13.5).bold(), Side::Center, blend(th.muted, th.ink, t));
            if h.clicked && !on {
                self.set(key, name);
            }
        }
        if self.button(id("hear", i), row.right(36.0), Some(PLAY), "", Look::Plain) {
            // The soft sound differs; the one it is used for is what the user wants to hear.
            let when = uses.iter().rev().find(|u| u.2 == name).map_or(When::Saved, |u| u.3);
            chime::play(when, name, cfg.sound_volume);
        }
        row.right(12.0);
        // Renaming and deleting keep the settings that mention the sound right.
        let moved = |u: &Ui, to: &str| uses.iter().filter(|s| *s.2 == name).for_each(|s| u.set(s.0, to));
        if let Some((_, draft)) = self.sound_name.clone().filter(|s| mine && s.0 == name) {
            self.g().fill(row, 9.0, th.field);
            self.g().frame(row, 9.0, 1.5, th.accent);
            let (text, done) = self.typing(id("sound-name", i), row.pad(8.0, 7.0), name, 14.0, false);
            let draft = text.unwrap_or(draft);
            if !done {
                self.sound_name = Some((name.into(), draft));
                return;
            }
            self.sound_name = None;
            match chime::rename(name, &draft) {
                Ok(new) if new != name => moved(self, &new),
                Ok(_) => {}
                Err(e) => self.toast(say!("ما تغير الاسم: {e}", "The name was not changed: {e}")),
            }
            return self.send("refresh");
        }
        if mine && self.button(id("drop-sound", i), row.left(34.0), Some(TRASH), "", Look::Quiet) && recycle(&[chime::file(name)]) {
            uses.iter().filter(|s| *s.2 == name).for_each(|s| self.set(s.0, chime::SOFT));
            self.send("refresh");
        }
        if mine && self.button(id("name-sound", i), row.left(34.0), Some(EDIT), "", Look::Quiet) {
            (self.sound_name, self.type_now) = (Some((name.into(), name.into())), true);
        }
        let own = [(chime::TROPHY, "تروفي"), (chime::SOFT, "هادي")].iter().find(|o| o.0 == name);
        match own {
            Some(o) => self.label(row, o.1, BODY, th.text),
            None => self.plain(|u| u.label(row, name, BODY, th.text)),
        }
    }

    /// The strip in the corner of the screen.
    fn over_game(&mut self, col: &mut Rect) {
        let (th, cfg) = (self.th, self.state.cfg.clone());
        let mut c = self.section(col, "حالة التسجيل فوق اللعبة", if cfg.overlay { 2 } else { 1 });
        self.switch(&mut c, "overlay", cfg.overlay, "خط رفيع بطرف الشاشة", "المايك، ونقطة لكل شاشة: حمراء إذا تسجل. ما يظهر في الفيديو.");
        if cfg.overlay {
            let mut row = self.row(&mut c, "مكانه", "على الشاشة الأساسية.");
            let corners = ["فوق يمين", "فوق يسار", "تحت يمين", "تحت يسار"];
            if let Some(i) = self.choice(id("corner", 0), row.left(400.0), &corners, Some(cfg.corner as usize)) {
                self.set("corner", i);
            }
        }
        if !cfg.overlay {
            return;
        }
        col.top(18.0);
        let card = col.top(158.0);
        self.card(card);
        let mut c = card.pad(22.0, 12.0);
        self.label(c.top(34.0), "متى يخضر المايك", HEAD, th.text);
        self.label(c.top(28.0), "اسحب الخط: إذا علا صوتك عليه يصير المايك أخضر. ما يغير التسجيل.", SMALL, th.muted);
        c.top(10.0);
        let bar = c.top(30.0).pad(4.0, 0.0);
        let voice = audio::voice();
        let loud = self.follow(id("voice", 0), voice.map_or(0.0, overlay::loudness));
        let level = cfg.voice_level as f32 / 100.0;
        self.g().fill(bar, 9.0, th.raised);
        self.g().round_clip(bar, 9.0);
        self.g().fill(
            Rect { x: bar.end() - bar.w * loud, w: bar.w * loud, ..bar },
            0.0,
            if loud >= level { rgb(0x3ddc84) } else { th.muted },
        );
        self.g().unround();
        let h = self.hit(id("voice-level", 0), bar.pad(-6.0, -6.0));
        let line = Rect::new(bar.end() - bar.w * level - 3.0, bar.y - 6.0, 6.0, bar.h + 12.0);
        self.g().fill(line, 3.0, if h.hover || h.held { th.accent } else { th.text });
        if h.held {
            let v = ((bar.end() - self.input.x) / bar.w * 100.0).round().clamp(0.0, 100.0) as u32;
            self.state.cfg.voice_level = v;
            if self.input.released {
                self.set("voice_level", v);
            }
        }
        let note = if voice.is_some() {
            "تكلم وشوف وين يوصل صوتك."
        } else {
            "يتحرك وقت ما البرنامج يحفظ أو يسجل والمايك شغال."
        };
        self.label(c, note, SMALL, th.muted);
        let pause = if unsafe { GetForegroundWindow() } == self.hwnd { 45 } else { 400 };
        unsafe { SetTimer(Some(self.hwnd), 3, pause, None) };
    }

    /// Roughly how much room the last minutes take.
    fn estimate(&mut self, col: &mut Rect) {
        let used: u64 = self.state.screens.iter().filter_map(|s| s.kept.as_ref()).map(|k| k.bytes.load(Relaxed)).sum();
        if used == 0 {
            return;
        }
        col.top(10.0);
        let place = crate::lang::tr(if self.state.cfg.replay_ram { "الرام" } else { "القرص" });
        let text = say!(
            "ياخذ الحين {} من {place}. يزيد مع الحركة والوضوح.",
            "Uses {} of the {place} now. More movement and quality need more.",
            size(used)
        );
        self.label(col.top(26.0), &text, SMALL, self.th.muted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_read_naturally() {
        let cases = [
            (30, "آخر 30 ثانية"),
            (60, "آخر دقيقة"),
            (90, "آخر دقيقة ونص"),
            (120, "آخر دقيقتين"),
            (300, "آخر 5 دقايق"),
            (900, "آخر 15 دقيقة"),
        ];
        for (s, text) in cases {
            assert_eq!(last(s), text);
        }
        assert_eq!((clock(65), clock(3725)), ("1:05".into(), "1:02:05".into()));
    }
}
