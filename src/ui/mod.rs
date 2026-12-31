//! The control window. It draws itself only when something changes and exists only while it is
//! open, so a closed window costs nothing during a game.
//!
//! Everything is laid out anew for each picture: a widget is a function that draws itself and says
//! whether it was just clicked.
// shortcut: screen readers see an empty window; answer WM_GETOBJECT with UI Automation if one is needed.
pub mod colours;
pub mod gfx;
pub mod note;
pub mod overlay;
pub mod pages;
pub mod pictures;
pub mod sounds;
pub mod studio;
pub mod watch;

use crate::config::{Config, Key};
use crate::editor::page::Editor;
use crate::record::store::Kept;
use crate::ui::gfx::*;
use crate::ui::pictures::{Pic, Pictures, halo};
use crate::ui::sounds::{Carry, Ear};
use crate::{App, WM_SCRIPT, WM_UI};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::time::{Instant, UNIX_EPOCH};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub const TITLE: Font = font(28.0).heavy();
pub const HEAD: Font = font(17.0).bold();
pub const BODY: Font = font(14.5);
pub const SMALL: Font = font(13.0);

/// Boxes are thin veils over the window's background, so its light shows through them.
#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Color,
    pub panel: Color,
    pub raised: Color,
    pub line: Color,
    /// Where something can be typed or filled in. Unlike the others it hides what is behind it.
    pub field: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    /// Text on the highlight colour.
    pub ink: Color,
    pub red: Color,
    pub white: Color,
    /// How strongly pictures light up the window.
    pub glow: f32,
    /// The window is bright.
    pub light: bool,
}

/// One colour per group of sounds, the same wherever the group appears.
const TRACKS: [u32; crate::config::MOST_GROUPS] = [0x5ed39a, 0x5ea8ff, 0xff7eb3, 0xff9f5a, 0xa58bff, 0x46cfdc];
const VOICE: u32 = 0xf2d45c;

impl Theme {
    pub fn new(cfg: &Config) -> Theme {
        let veil = |c: u32, a: f32| fade(rgb(c), a);
        let common = Theme {
            bg: rgb(0x0f1014),
            panel: veil(0xffffff, 0.055),
            raised: veil(0xffffff, 0.10),
            line: veil(0xffffff, 0.15),
            field: rgb(0x1a1b21),
            text: rgb(0xf5f5f8),
            muted: rgb(0xa9acb8),
            accent: rgb(cfg.accent),
            ink: rgb(if dark(rgb(cfg.accent)) { 0xffffff } else { 0x17130c }),
            red: rgb(0xe5484d),
            white: rgb(0xffffff),
            glow: 0.55,
            light: false,
        };
        let light = cfg.back.map_or(cfg.light, |c| brightness(rgb(c)) > 0.18);
        if let Some(bg) = cfg.back.map(rgb) {
            // Greys that fit the usual background would get lost on others.
            let mix = |c: u32, t: f32| blend(bg, rgb(c), t);
            let (field, muted) =
                if light { (mix(0xffffff, 0.85), mix(0x101116, 0.78)) } else { (mix(0xffffff, 0.06), mix(0xffffff, 0.68)) };
            let new = Theme::new(&Config { back: None, light, ..cfg.clone() });
            return Theme { bg, field, muted, ..new };
        }
        if !light {
            return common;
        }
        Theme {
            bg: rgb(0xeff0f4),
            panel: veil(0xffffff, 0.78),
            raised: veil(0x14161f, 0.075),
            line: veil(0x14161f, 0.14),
            field: rgb(0xffffff),
            text: rgb(0x16171d),
            muted: rgb(0x595d6b),
            glow: 0.28,
            light: true,
            ..common
        }
    }

    /// The colour of a sound track. The microphone is always the last one.
    pub fn track(&self, i: usize, voice: bool) -> Color {
        let color = rgb(if voice { VOICE } else { TRACKS[i % TRACKS.len()] });
        // Bright colours get lost on a light window.
        if self.light { blend(color, rgb(0), 0.24) } else { color }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Home,
    Clips,
    Sounds,
    Studio,
    Games,
    Settings,
    Editor,
    Watch,
}

impl Page {
    /// It has the window to itself, without the strip of pages.
    fn alone(self) -> bool {
        matches!(self, Page::Editor | Page::Watch)
    }
}

#[derive(Clone)]
pub struct ScreenState {
    pub primary: bool,
    pub rect: RECT,
    /// Saves its last minutes.
    pub save_key: Key,
    /// Starts and stops its recording.
    pub record_key: Key,
    /// When its recording began.
    pub recording: Option<i64>,
    /// How much of its last minutes is kept, if any are.
    pub kept: Option<Arc<Kept>>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Replay,
    Recording,
    Edited,
}

pub struct Clip {
    pub name: String,
    /// Milliseconds since 1970.
    pub time: u64,
    pub size: u64,
    pub kind: Kind,
    /// Counted from 1.
    pub screen: Option<u32>,
    pub game: Option<String>,
}

/// What the program last told the window.
#[derive(Default)]
pub struct State {
    pub cfg: Config,
    pub screens: Vec<ScreenState>,
    pub game: Option<String>,
    pub taken: Vec<Key>,
    pub free: Option<u64>,
    pub clips: Vec<Clip>,
    /// (program, title of its window).
    pub programs: Vec<(String, String)>,
    pub mics: Vec<String>,
    /// Names of the graphics cards.
    pub cards: Vec<String>,
    /// The names of the user's own sounds.
    pub sounds: Vec<String>,
    /// The number of a newer version, and whether it is being installed.
    pub update: Option<String>,
    pub updating: bool,
}

#[derive(Default)]
pub struct Input {
    pub x: f32,
    pub y: f32,
    inside: bool,
    pub pressed: bool,
    pub released: bool,
    pub double: bool,
    pub wheel: f32,
    /// A key that no widget has used yet.
    pub key: Option<u16>,
    pub ctrl: bool,
    pub shift: bool,
}

#[derive(Clone, Copy, Default)]
pub struct Hit {
    pub hover: bool,
    pub held: bool,
    pub clicked: bool,
}

/// To the window itself: fill the screen, or stop that.
const WM_FULL: u32 = WM_APP + 40;
/// The strip at the top, which is also what the window is moved by.
pub const BAR: f32 = 56.0;

/// A box to type in is Windows' own, so selecting, pasting and Arabic behave as everywhere.
struct Typing {
    id: u64,
    hwnd: HWND,
    font: HFONT,
    back: HBRUSH,
    colors: (COLORREF, COLORREF),
    changed: Option<String>,
    left: bool,
    /// Still part of the page.
    used: bool,
}

impl Drop for Typing {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteObject(self.font.into());
            let _ = DeleteObject(self.back.into());
        }
    }
}

#[derive(Default)]
struct Scroll {
    at: f32,
    to: f32,
    most: f32,
}

pub struct Ui {
    pub hwnd: HWND,
    pub main: HWND,
    pub s: Surface,
    pub th: Theme,
    pub input: Input,
    pub state: State,
    pub page: Page,
    pub tab: usize,
    pub filter: usize,
    /// Only clips of this game.
    pub of_game: Option<String>,
    /// An open list of choices: its id.
    pub open: u64,
    pub deleting: Option<String>,
    /// Clips are being chosen, and the names of those that are.
    pub selecting: bool,
    pub marked: Vec<String>,
    /// Pictures of what notes can look like, and for which colour and language.
    pub looks: Option<((u32, bool), Vec<windows::Win32::Graphics::Direct2D::ID2D1Bitmap>)>,
    /// The hotkey being changed: 0 saves the last minutes, then one per screen.
    pub capturing: Option<usize>,
    pub editor: Option<Editor>,
    pub watch: Option<watch::Watch>,
    /// How loud clips are played, and whether they are silent for now.
    volume: f32,
    quiet: bool,
    /// How clips are played, until the program ends.
    tune: watch::Tune,
    /// The window fills the screen; this is where it was before.
    full: Option<WINDOWPLACEMENT>,
    no_cursor: bool,
    /// Something fills the screen in front of the window.
    covered: bool,
    typing: Option<Typing>,
    /// The open field for a colour.
    picking: Option<colours::Picking>,
    /// Put the cursor into the next box to type in and select what is there.
    pub type_now: bool,
    /// What the programs of the computer play, while the page about it is open.
    pub ear: Option<Ear>,
    /// The program that is being moved to another group.
    pub carry: Option<Carry>,
    /// The group whose name is being changed.
    pub naming: Option<usize>,
    /// The sound whose name is being changed, and the new name so far.
    pub sound_name: Option<(String, String)>,
    pub studio: studio::Studio,
    /// Moves or stretches a layer, in the studio or in the editor.
    grip: Option<studio::Grip>,
    /// Which half of a layer's settings is open.
    layer_tab: usize,
    /// How large the layers are that can be arranged now, as fractions of the picture.
    boxes: HashMap<usize, (f32, f32)>,
    pub pics: Pictures,
    pub logo: Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap>,
    /// Pictures that light up the background, and where they were.
    pub lights: Vec<(Pic, Rect)>,
    /// What in the strip at the top reacts to the mouse.
    solid: Vec<Rect>,
    /// Where clicks count at the moment.
    clip: Rect,
    /// Drawn under something that covers it.
    pub blocked: bool,
    active: u64,
    focus: u64,
    order: Vec<u64>,
    focus_box: Option<Rect>,
    reveal: bool,
    values: HashMap<u64, f32>,
    scrolls: HashMap<u64, Scroll>,
    scrolling: Option<u64>,
    /// Draw another picture right after this one.
    pub again: bool,
    step: f32,
    drawn: Instant,
    pub cursor: PCWSTR,
    /// Another colour than the usual for sliders.
    pub tint: Option<Color>,
    toast: Option<(String, Instant)>,
    /// How much of the new version has arrived, in percent.
    pub updating: Option<usize>,
    /// The mouse was used last, so keyboard focus is not shown.
    pub still: bool,
}

/// The program's main window, which receives messages from other threads.
static MAIN: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static UI: RefCell<Option<Box<Ui>>> = const { RefCell::new(None) };
    static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

pub const fn id(name: &str, n: usize) -> u64 {
    let b = name.as_bytes();
    let (mut h, mut i) = (0xcbf2_9ce4_8422_2325 ^ n as u64, 0);
    while i < b.len() {
        h = (h ^ b[i] as u64).wrapping_mul(0x100_0000_01b3);
        i += 1;
    }
    h | 1
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Plain,
    /// The one thing most people come to do.
    Accent,
    Danger,
    /// Only visible under the mouse.
    Quiet,
}

impl Ui {
    pub fn g(&self) -> &Canvas {
        &self.s.canvas
    }

    pub fn send(&self, command: impl Into<String>) {
        let text = Box::into_raw(Box::new(command.into()));
        if unsafe { PostMessageW(Some(self.main), WM_UI, WPARAM(0), LPARAM(text as isize)) }.is_err() {
            drop(unsafe { Box::from_raw(text) });
        }
    }

    pub fn set(&self, key: &str, value: impl std::fmt::Display) {
        self.send(format!("set {key} = {value}"));
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
        self.redraw();
    }

    pub fn redraw(&self) {
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    pub fn go(&mut self, page: Page) {
        self.page = page;
        self.open = 0;
        self.deleting = None;
        self.stop_selecting();
        (self.carry, self.naming, self.sound_name) = (None, None, None);
        self.values.insert(id("page", 0), 0.0);
        self.again = true;
        self.send("refresh");
    }

    /// Draws a part that shows what the user made, such as a video or a text on it, and nothing to translate.
    pub fn plain<T>(&mut self, draw: impl FnOnce(&mut Ui) -> T) -> T {
        self.g().words.set(false);
        let out = draw(self);
        self.g().words.set(true);
        out
    }

    /// The user has picked this file; `what` is the command that asked for it.
    pub fn picked(&mut self, what: &str, file: PathBuf) {
        match what {
            "sound" => {
                std::thread::spawn(move || match crate::chime::add(&file) {
                    // The command plays it, and the window learns of it.
                    Ok(name) => later(move |u| u.set("sound_saved", name)),
                    Err(e) => later(move |u| u.toast(say!("ما قدرت أستخدم هذا الصوت: {e}", "This sound cannot be used: {e}"))),
                });
            }
            _ => self.pictured(if what == "model" { crate::studio::Kind::Figure } else { crate::studio::Kind::Image }, file),
        }
    }

    // ---- What the mouse and keyboard do to a box ----

    pub fn hit(&mut self, id: u64, r: Rect) -> Hit {
        if self.blocked {
            return Hit::default();
        }
        self.order.push(id);
        if r.y < BAR && self.scrolling.is_none() {
            self.solid.push(r);
        }
        if self.focus == id {
            self.focus_box = Some(r);
            if self.reveal
                && let Some(s) = self.scrolling.and_then(|s| self.scrolls.get_mut(&s))
            {
                self.reveal = false;
                let up = (self.clip.y + 20.0 - r.y).max(0.0);
                let down = (r.foot() + 20.0 - self.clip.foot()).max(0.0);
                s.to = (s.to + down - up).clamp(0.0, s.most);
                self.again = true;
            }
        }
        let over = self.input.inside && r.both(self.clip).has(self.input.x, self.input.y);
        if over && self.input.pressed {
            self.active = id;
            self.focus = id;
            self.still = true;
            // Several boxes may lie here; the next picture shows which one won.
            self.again = true;
        }
        let held = self.active == id;
        let mut clicked = held && over && self.input.released;
        if self.focus == id && matches!(self.input.key, Some(k) if k == VK_RETURN.0 || k == VK_SPACE.0) {
            self.input.key = None;
            clicked = true;
        }
        let hover = over && (self.active == 0 || held);
        if hover {
            self.cursor = IDC_HAND;
        }
        self.again |= clicked;
        Hit { hover, held, clicked }
    }

    /// Moves a remembered value towards `to` over the next pictures.
    pub fn ease(&mut self, id: u64, to: f32) -> f32 {
        let v = self.values.entry(id).or_insert(to);
        *v += (to - *v) * (1.0 - (-self.step * 18.0).exp());
        if (to - *v).abs() < 0.004 {
            *v = to;
        } else {
            self.again = true;
        }
        *v
    }

    /// The same, slowly enough to be a mood rather than an answer.
    pub fn ease_slow(&mut self, id: u64, to: f32) -> f32 {
        let step = self.step;
        self.step *= 0.2;
        let v = self.ease(id, to);
        self.step = step;
        v
    }

    /// Like `ease`, for what moves all the time: it does not ask for another picture by itself.
    pub fn follow(&mut self, id: u64, to: f32) -> f32 {
        let again = self.again;
        let v = self.ease(id, to);
        self.again = again;
        v
    }

    pub fn set_value(&mut self, id: u64, to: f32) {
        self.values.insert(id, to);
    }

    /// The box to type in is about something that is gone.
    pub fn forget_typing(&mut self) {
        self.typing = None;
    }

    // ---- Widgets ----

    pub fn label(&self, r: Rect, text: &str, f: Font, c: Color) {
        self.g().text(r, text, f, Side::Right, c);
    }

    pub fn button(&mut self, id: u64, r: Rect, icon: Option<char>, text: &str, look: Look) -> bool {
        let h = self.hit(id, r);
        let t = self.ease(id, if h.held { 1.4 } else { h.hover as u8 as f32 });
        let th = self.th;
        let (back, ink) = match look {
            Look::Plain => (blend(th.raised, th.line, t), th.text),
            Look::Accent => (blend(th.accent, th.white, t * 0.22), th.ink),
            Look::Danger => (blend(th.red, rgb(0), t * 0.15), th.white),
            Look::Quiet => (fade(th.line, t * 0.7), blend(th.muted, th.text, t.min(1.0))),
        };
        self.g().fill(r, 11.0, back);
        self.face(r, icon, text, ink);
        h.clicked
    }

    /// An icon and a text together in the middle of a box.
    pub fn face(&self, r: Rect, icon: Option<char>, text: &str, ink: Color) {
        let f = if r.h >= 46.0 { font(16.5).heavy() } else { font(14.0).bold() };
        let size = f.size + 1.5;
        let (g, gap) = (self.g(), if icon.is_some() && !text.is_empty() { 9.0 } else { 0.0 });
        let sign = if icon.is_some() { size } else { 0.0 };
        let w = g.width(text, f).min((r.w - sign - gap - 12.0).max(0.0));
        let mut line = r.middle(w + gap + sign, r.h);
        if let Some(i) = icon {
            g.icon(line.right(sign), i, size, ink);
            line.right(gap);
        }
        g.text(line, text, f, Side::Center, ink);
    }

    /// How wide a button with this content should be.
    pub fn fit(&self, icon: bool, text: &str) -> f32 {
        self.g().width(text, font(14.0).bold()) + if icon { 57.0 } else { 34.0 }
    }

    pub fn toggle(&mut self, id: u64, r: Rect, on: bool) -> bool {
        let r = r.middle(46.0, 26.0);
        let h = self.hit(id, r);
        let (t, th) = (self.ease(id, on as u8 as f32), self.th);
        self.g().fill(r, 13.0, blend(fade(th.text, 0.22), th.accent, t));
        // "On" is on the left, where a right-to-left line leads.
        let x = r.end() - 13.0 - t * 20.0;
        self.g().circle(x, r.y + 13.0, if h.hover { 9.6 } else { 9.0 }, blend(th.white, th.ink, t));
        h.clicked
    }

    /// A row of choices of which one is taken. Returns the one just clicked.
    pub fn choice(&mut self, name: u64, r: Rect, options: &[&str], chosen: Option<usize>) -> Option<usize> {
        let th = self.th;
        self.g().fill(r, 12.0, th.raised);
        let w = (r.w - 8.0) / options.len() as f32;
        if let Some(c) = chosen {
            let at = self.ease(name, c as f32);
            self.g().fill(Rect::new(r.end() - 4.0 - w * (at + 1.0), r.y + 4.0, w, r.h - 8.0), 9.0, th.accent);
        }
        let mut clicked = None;
        let mut row = r.pad(4.0, 4.0);
        for (i, o) in options.iter().enumerate() {
            let cell = row.right(w);
            let h = self.hit(name.wrapping_add(i as u64 * 2 + 2), cell);
            let ink = if chosen == Some(i) {
                th.ink
            } else if h.hover {
                th.text
            } else {
                th.muted
            };
            self.g().text(cell, o, font(14.0).bold(), Side::Center, ink);
            if h.clicked && chosen != Some(i) {
                clicked = Some(i);
            }
        }
        clicked
    }

    /// Grows from the right. Returns the new value (0 to 1) while it moves, and whether it was let go.
    pub fn slider(&mut self, id: u64, r: Rect, value: f32) -> Option<(f32, bool)> {
        let h = self.hit(id, r.pad(-8.0, 0.0));
        let mut now = value;
        if h.held {
            now = ((r.end() - self.input.x) / r.w).clamp(0.0, 1.0);
        }
        let mut key = 0.0;
        if self.focus == id && !self.blocked {
            key = match self.input.key.map(VIRTUAL_KEY) {
                Some(VK_UP | VK_LEFT) => 0.05,
                Some(VK_DOWN | VK_RIGHT) => -0.05,
                _ => 0.0,
            };
            if key != 0.0 {
                self.input.key = None;
                now = (value + key).clamp(0.0, 1.0);
            }
        }
        let (th, y) = (self.th, r.y + r.h / 2.0);
        self.g().fill(Rect::new(r.x, y - 2.5, r.w, 5.0), 2.5, th.line);
        self.g().fill(Rect::new(r.end() - r.w * now, y - 2.5, r.w * now, 5.0), 2.5, self.tint.unwrap_or(th.accent));
        let size = 8.0 + self.ease(id, (h.hover || h.held) as u8 as f32) * 1.5;
        self.g().circle(r.end() - r.w * now, y, size, th.text);
        (h.held || key != 0.0).then_some((now, (h.held && self.input.released) || key != 0.0))
    }

    /// A slider for how loud something is: 1 in the middle, 10 at the end, which 20 dB are.
    pub fn volume(&mut self, id: u64, r: Rect, volume: f32) -> Option<(f32, bool)> {
        self.slider(id, r, place(volume)).map(|(at, done)| (gain(at), done))
    }

    /// A big button that shows its hotkey. `icon` is what stands before the text; nothing means a red dot.
    pub fn keyed(&mut self, id: u64, r: Rect, icon: Option<char>, text: &str, key: Key, look: Look) -> bool {
        let hit = self.button(id, r, None, "", look);
        let ink = match look {
            Look::Accent => self.th.ink,
            Look::Danger => self.th.white,
            _ => self.th.text,
        };
        let (key, f) = (key.shown(), font(16.0).heavy());
        let (g, chip) = (self.g(), if key.is_empty() { 0.0 } else { self.g().width(&key, font(12.5).bold()) + 18.0 });
        let gap = if key.is_empty() { 0.0 } else { 12.0 };
        let words = g.width(text, f) + 4.0;
        let mut face = r.middle((words + chip + gap + 28.0).min(r.w - 12.0), r.h);
        let sign = face.right(18.0);
        match icon {
            Some(i) => g.icon(sign, i, 17.0, ink),
            None => g.circle(sign.x + 9.0, sign.y + sign.h / 2.0, 7.0, self.th.red),
        }
        face.right(10.0);
        if !key.is_empty() {
            self.key(face.left(chip).middle(chip, 26.0), &key, ink);
            face.left(gap);
        }
        self.label(face, text, f, ink);
        hit
    }

    /// A key as it looks on a keyboard.
    pub fn key(&self, r: Rect, key: &str, ink: Color) {
        self.g().frame(r, 6.0, 1.2, fade(ink, 0.45));
        self.g().text(r, key, font(12.5).bold(), Side::Center, ink);
    }

    pub fn card(&self, r: Rect) {
        self.g().fill(r, 18.0, self.th.panel);
    }

    // ---- Places ----

    /// Starts a part of the window that scrolls and returns where its content goes.
    pub fn begin_scroll(&mut self, key: u64, view: Rect) -> Rect {
        let over = self.input.inside && view.has(self.input.x, self.input.y) && !self.blocked;
        let (wheel, step) = (if over { std::mem::take(&mut self.input.wheel) } else { 0.0 }, self.step);
        let s = self.scrolls.entry(key).or_default();
        s.to = (s.to - wheel * 110.0).clamp(0.0, s.most);
        s.at += (s.to - s.at) * (1.0 - (-step * 20.0).exp());
        if (s.to - s.at).abs() < 0.4 {
            s.at = s.to;
        } else {
            self.again = true;
        }
        let at = (s.at * self.s.scale).round() / self.s.scale;
        self.scrolling = Some(key);
        self.clip = view;
        self.g().clip(view);
        Rect { y: view.y - at, h: 1e5, ..view }
    }

    /// `end` is where the content stopped.
    pub fn end_scroll(&mut self, key: u64, view: Rect, end: f32) {
        self.g().unclip();
        self.clip = self.s.size();
        self.scrolling = None;
        let s = self.scrolls.entry(key).or_default();
        s.most = (end + s.at - view.foot()).max(0.0);
        let (at, all) = (s.at, view.h + s.most);
        if s.most > 1.0 {
            // Beside the content, on the side opposite to where lines begin.
            let mut track = Rect::new(view.x + 5.0, view.y + 6.0, 6.0, view.h - 12.0);
            let bar = Rect { y: track.y + at / all * track.h, h: (view.h / all * track.h).max(28.0), ..track };
            track = track.pad(-5.0, 0.0);
            let h = self.hit(key, track);
            if h.held {
                let to = ((self.input.y - track.y) / track.h * all - view.h / 2.0).clamp(0.0, all - view.h);
                self.scrolls.entry(key).and_modify(|s| (s.at, s.to) = (to, to));
            }
            self.g().fill(bar, 3.0, if h.hover || h.held { self.th.muted } else { self.th.line });
        }
    }

    // ---- One picture ----

    fn frame(&mut self) {
        self.step = self.drawn.elapsed().as_secs_f32().min(0.05);
        self.drawn = Instant::now();
        self.again = false;
        self.cursor = IDC_ARROW;
        self.clip = self.s.size();
        self.focus_box = None;
        self.keys();
        self.order.clear();
        self.th = Theme::new(&self.state.cfg);
        self.collect_pictures();
        self.g().words.set(true);
        self.s.begin(self.th.bg);
        let mut all = self.s.size();
        self.solid.clear();
        self.light(all);
        if self.page != Page::Sounds {
            self.ear = None;
        }
        if self.page != Page::Studio && self.studio.busy() {
            self.finish_studio();
            // Its cameras turn off with it.
            self.studio = studio::Studio::default();
        }
        let bar = all.top(BAR);
        match self.page {
            Page::Editor => self.editor_page(bar, all),
            Page::Watch => self.watch_page(bar, all),
            _ => self.bar(bar),
        }
        if !self.page.alone() && self.state.update.is_some() {
            self.new_version(&mut all);
        }
        match self.page {
            Page::Editor | Page::Watch => {}
            Page::Home => self.home(all),
            Page::Clips => self.clips(all),
            Page::Sounds => self.sounds(all),
            Page::Studio => self.studio_page(all),
            Page::Games => self.games(all),
            Page::Settings => self.settings(all),
        }
        if self.typing.take_if(|t| !std::mem::take(&mut t.used)).is_some() {
            // It covered a part of the picture.
            self.again = true;
        }
        if let (true, Some(r)) = (!self.still, self.focus_box) {
            self.g().frame(r.pad(-3.0, -3.0), 11.0, 2.0, self.th.text);
        }
        self.draw_toast();
        if self.s.show().is_err() {
            self.recover();
        }
        if self.input.released {
            self.active = 0;
        }
        let i = &mut self.input;
        (i.pressed, i.released, i.double, i.wheel, i.key) = (false, false, false, 0.0, None);
        unsafe {
            if self.no_cursor {
                SetCursor(None);
            } else if let Ok(c) = LoadCursorW(None, self.cursor) {
                SetCursor(Some(c));
            }
        }
        if self.again {
            self.redraw();
        }
    }

    /// The light the screens throw on the window.
    fn light(&mut self, all: Rect) {
        let lights = std::mem::take(&mut self.lights);
        if self.page == Page::Home {
            for (pic, r) in &lights {
                if let Some(b) = self.pics.glow(pic) {
                    self.g().stretch(halo(*r), &b, self.th.glow);
                }
            }
        } else if !self.page.alone() {
            // Elsewhere only a trace of it, from above.
            for i in 0..self.state.screens.len().min(2) {
                if let Some(b) = self.pics.glow(&Pic::Screen(i)) {
                    let half = Rect::new(if i == 0 { all.w / 2.0 } else { 0.0 }, -260.0, all.w / 2.0, 300.0);
                    self.g().stretch(halo(half), &b, self.th.glow * 0.7);
                }
            }
        }
    }

    /// A box to type in. Returns the text if it has changed, and whether the user is done with it.
    pub fn typing(&mut self, id: u64, r: Rect, text: &str, size: f32, lines: bool) -> (Option<String>, bool) {
        let scale = self.s.scale;
        let px = |v: f32| (v * scale).round() as i32;
        if self.typing.as_ref().is_none_or(|t| t.id != id) {
            self.typing = None;
            let color = |c: Color| COLORREF(u32::from_le_bytes([(c.r * 255.0) as u8, (c.g * 255.0) as u8, (c.b * 255.0) as u8, 0]));
            let (ink, back) = (color(self.th.text), color(self.th.field));
            let text = HSTRING::from(text.replace('\n', "\r\n"));
            let scroll = if lines { ES_AUTOVSCROLL } else { ES_AUTOVSCROLL | ES_AUTOHSCROLL };
            // Even a single line takes the Enter key, which then shows up in the text. Without the
            // vertical one it would refuse a second line and Enter would do nothing.
            let reading = if crate::lang::english() { WINDOW_EX_STYLE(0) } else { WS_EX_RTLREADING };
            let style = WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WINDOW_STYLE((ES_MULTILINE | scroll | ES_WANTRETURN | ES_RIGHT) as u32);
            unsafe {
                let made = CreateWindowExW(reading, w!("EDIT"), &text, style, 0, 0, 10, 10, Some(self.hwnd), None, None, None);
                let Ok(hwnd) = made else { return (None, true) };
                let (set, clip, quality) = (DEFAULT_CHARSET, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY);
                let weight = if lines { 400 } else { 600 };
                let font = CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, set, OUT_DEFAULT_PRECIS, clip, quality, 0, w!("Segoe UI"));
                SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
                let back_brush = CreateSolidBrush(back);
                self.typing =
                    Some(Typing { id, hwnd, font, back: back_brush, colors: (ink, back), changed: None, left: false, used: true });
            }
        }
        let now = std::mem::take(&mut self.type_now);
        let (window, Some(t)) = (self.hwnd, &mut self.typing) else { return (None, true) };
        t.used = true;
        unsafe {
            let (at, mut is) = ((px(r.x), px(r.y), px(r.w), px(r.h)), RECT::default());
            let _ = GetWindowRect(t.hwnd, &mut is);
            let mut corner = [POINT { x: is.left, y: is.top }];
            MapWindowPoints(None, Some(window), &mut corner);
            if (corner[0].x, corner[0].y, is.right - is.left, is.bottom - is.top) != at {
                let _ = MoveWindow(t.hwnd, at.0, at.1, at.2, at.3, true);
            }
            if now {
                let _ = SetFocus(Some(t.hwnd));
                SendMessageW(t.hwnd, windows::Win32::UI::Controls::EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
        }
        let text = t.changed.take();
        let entered = !lines && text.as_ref().is_some_and(|t| t.contains('\n'));
        (text.map(|t| if lines { t } else { t.replace('\n', "") }), std::mem::take(&mut t.left) || entered)
    }

    /// What the box to type in says.
    fn typed(&mut self, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        let t = self.typing.as_mut().filter(|t| t.hwnd.0 as isize == l.0)?;
        if msg == WM_CTLCOLOREDIT {
            unsafe {
                SetTextColor(HDC(w.0 as _), t.colors.0);
                SetBkColor(HDC(w.0 as _), t.colors.1);
            }
            return Some(LRESULT(t.back.0 as isize));
        }
        match (w.0 >> 16) as u32 {
            EN_CHANGE => {
                let mut text = vec![0u16; unsafe { GetWindowTextLengthW(t.hwnd) } as usize + 1];
                let n = unsafe { GetWindowTextW(t.hwnd, &mut text) } as usize;
                t.changed = Some(String::from_utf16_lossy(&text[..n]).replace("\r\n", "\n"));
            }
            EN_KILLFOCUS => t.left = true,
            _ => return None,
        }
        Some(LRESULT(0))
    }

    /// The graphics card was reset, by a driver update for example.
    fn recover(&mut self) {
        if let Ok(s) = Surface::new(self.hwnd, self.s.scale) {
            (self.editor, self.watch) = (None, None);
            if self.full.is_some() {
                let _ = unsafe { PostMessageW(Some(self.hwnd), WM_FULL, WPARAM(0), LPARAM(0)) };
            }
            if self.page.alone() {
                self.page = Page::Clips;
            }
            self.pics.clear();
            (self.logo, self.looks) = (None, None);
            self.studio = studio::Studio::default();
            self.s = s;
            self.again = true;
        }
    }

    fn keys(&mut self) {
        let Some(key) = self.input.key.map(VIRTUAL_KEY) else { return };
        if key == VK_TAB && !self.order.is_empty() {
            let n = self.order.len();
            let now = self.order.iter().position(|i| *i == self.focus);
            let next = match (now, self.input.shift) {
                (None, false) => 0,
                (None, true) => n - 1,
                (Some(i), false) => (i + 1) % n,
                (Some(i), true) => (i + n - 1) % n,
            };
            self.focus = self.order[next];
            (self.still, self.reveal, self.input.key) = (false, true, None);
        }
        if key == VK_ESCAPE && (self.open != 0 || self.deleting.is_some() || self.carry.is_some()) {
            (self.open, self.deleting, self.carry, self.input.key) = (0, None, None, None);
        }
    }

    fn draw_toast(&mut self) {
        let Some((text, since)) = &self.toast else { return };
        let left = 6.0 - since.elapsed().as_secs_f32();
        if left <= 0.0 {
            self.toast = None;
            return;
        }
        let (all, f) = (self.s.size(), font(14.5).bold());
        let (w, h) = self.g().measure(text, f.wrap(), all.w * 0.6);
        let r = Rect::new((all.w - w - 44.0) / 2.0, all.h - h - 50.0, w + 44.0, h + 22.0);
        let c = fade(self.th.text, left.min(0.25) * 4.0);
        self.g().fill(r, 12.0, c);
        self.g().text(r.pad(21.0, 11.0), text, f.wrap(), Side::Center, fade(self.th.bg, c.a));
        unsafe { SetTimer(Some(self.hwnd), 3, if left < 0.3 { 15 } else { ((left - 0.25) * 1000.0) as u32 }, None) };
    }

    fn collect_pictures(&mut self) {
        self.pics.collect(&self.s.canvas);
    }

    /// The key that saves every screen, those that save one, and those that record one, and how many
    /// there are of each of the last two.
    pub fn all_keys(&self) -> (Vec<Key>, usize) {
        let c = &self.state.cfg;
        let n = self.state.screens.len().max(c.hotkeys.len()).max(c.record_keys.len());
        let full = |list: &[Key]| (0..n).map(|i| list.get(i).copied().unwrap_or(Key::NONE)).collect::<Vec<_>>();
        ([vec![c.replay_key], full(&c.hotkeys), full(&c.record_keys)].concat(), n)
    }

    fn capture_key(&mut self, code: u32) {
        let Some(slot) = self.capturing else { return };
        if [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].contains(&VIRTUAL_KEY(code as u16)) {
            return;
        }
        self.capturing = None;
        self.again = true;
        if code != VK_ESCAPE.0 as u32 {
            let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
            let mods = [(VK_CONTROL, MOD_CONTROL), (VK_MENU, MOD_ALT), (VK_SHIFT, MOD_SHIFT)];
            let key = Key { mods: mods.iter().filter(|m| down(m.0)).map(|m| m.1.0).sum(), code };
            let clear = key == Key { mods: 0, code: VK_BACK.0 as u32 };
            if key.allowed() || clear {
                let (mut keys, n) = self.all_keys();
                // A key that something else uses changes places with this one.
                match keys.iter().position(|k| *k == key) {
                    Some(other) => keys.swap(other, slot),
                    None => keys[slot] = if clear { Key::NONE } else { key },
                }
                let text = |keys: &[Key]| keys.iter().map(Key::to_string).collect::<Vec<_>>().join(", ");
                self.set("replay_key", keys[0]);
                self.set("hotkeys", text(&keys[1..=n]));
                self.set("record_keys", text(&keys[n + 1..]));
            } else {
                self.toast("هذا الزر ما ينفع لحاله. استخدم F1 إلى F11، أو حرف مع Ctrl أو Alt.");
            }
        }
        self.send("keys on");
        self.redraw();
    }

    /// Nobody can see the window.
    fn pause(&mut self) {
        if let Some(e) = &mut self.editor {
            e.pause();
        }
        self.watch.iter().for_each(watch::Watch::pause);
    }

    /// Follows the window: whether it is worth refreshing what it shows.
    fn tick(&mut self, timer: usize) {
        unsafe {
            if self.covered || IsIconic(self.hwnd).as_bool() {
                // The next picture starts it again.
                if timer == 3 {
                    let _ = KillTimer(Some(self.hwnd), 3);
                }
                return;
            }
            match timer {
                // Running clocks and buffers.
                1 if !self.page.alone() && self.state.screens.iter().any(|s| s.recording.is_some() || s.kept.is_some()) => self.redraw(),
                // The small pictures of the screens, only while the user is looking.
                2 if matches!(self.page, Page::Home | Page::Studio) && GetForegroundWindow() == self.hwnd => {
                    for i in 0..self.state.screens.len() {
                        self.pics.refresh(Pic::Screen(i));
                    }
                }
                3 => {
                    let _ = KillTimer(Some(self.hwnd), 3);
                    self.redraw();
                }
                _ => {}
            }
        }
    }

    /// The thin border belongs to Windows, but its colour should match.
    fn dress(&self) {
        let dark = BOOL(!Theme::new(&self.state.cfg).light as i32);
        let _ = unsafe { DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4) };
    }

    /// What a place in the strip at the top is for Windows: free parts of it move the window.
    // shortcut: resting on the middle button does not offer Windows' layouts; answer HTMAXBUTTON there
    // and draw it from the WM_NC messages if anybody misses them (Win+Z shows them anyway).
    fn moves(&self, x: f32, y: f32) -> bool {
        y < BAR && !self.solid.iter().any(|r| r.has(x, y))
    }
}

/// Opens the window, or brings it forward. `main` receives its commands as WM_UI.
pub fn show(main: HWND) -> std::result::Result<(), String> {
    let old = WINDOW.get();
    if !old.is_invalid() {
        unsafe {
            if IsIconic(old).as_bool() {
                let _ = ShowWindow(old, SW_RESTORE);
            }
            let _ = SetForegroundWindow(old);
        }
        return Ok(());
    }
    MAIN.store(main.0 as isize, Relaxed);
    create(main).map_err(|e| e.message())
}

fn create(main: HWND) -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: w!("recorder-ui"),
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
            ..Default::default()
        };
        // Fails harmlessly when the window is opened a second time.
        RegisterClassW(&class);
        let scale = GetDpiForSystem() as f32 / 96.0;
        let (w, h) = ((1280.0 * scale) as i32, (860.0 * scale) as i32);
        let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - h) / 2);
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
        let hwnd =
            CreateWindowExW(WS_EX_APPWINDOW, w!("recorder-ui"), w!("ODS"), style, x, y.max(0), w, h, None, None, Some(instance), None)?;
        let s = match Surface::new(hwnd, GetDpiForWindow(hwnd) as f32 / 96.0) {
            Ok(s) => s,
            Err(e) => {
                let _ = DestroyWindow(hwnd);
                return Err(e);
            }
        };
        let cfg = Config::default();
        let ui = Ui {
            hwnd,
            main,
            s,
            th: Theme::new(&cfg),
            input: Input::default(),
            state: State::default(),
            page: Page::Home,
            tab: 0,
            filter: 0,
            of_game: None,
            open: 0,
            deleting: None,
            selecting: false,
            marked: vec![],
            looks: None,
            capturing: None,
            editor: None,
            watch: None,
            tune: watch::Tune::PLAIN,
            volume: 1.0,
            quiet: false,
            full: None,
            no_cursor: false,
            covered: false,
            typing: None,
            picking: None,
            type_now: false,
            ear: None,
            carry: None,
            naming: None,
            sound_name: None,
            studio: studio::Studio::default(),
            grip: None,
            layer_tab: 0,
            boxes: HashMap::new(),
            pics: Pictures::new(hwnd),
            logo: None,
            lights: vec![],
            solid: vec![],
            clip: Rect::default(),
            blocked: false,
            active: 0,
            focus: 0,
            order: vec![],
            focus_box: None,
            reveal: false,
            values: HashMap::new(),
            scrolls: HashMap::new(),
            scrolling: None,
            again: false,
            step: 0.0,
            drawn: Instant::now(),
            cursor: IDC_ARROW,
            tint: None,
            toast: None,
            updating: None,
            still: true,
        };
        UI.with(|u| *u.borrow_mut() = Some(Box::new(ui)));
        WINDOW.set(hwnd);
        // Asks for the size again, now that the answer leaves out the title bar.
        SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)?;
        SetTimer(Some(hwnd), 1, 500, None);
        SetTimer(Some(hwnd), 2, 2000, None);
        Ok(())
    }
}

/// Lets the window appear once it has something to show.
pub fn reveal() {
    let hwnd = WINDOW.get();
    unsafe {
        if !hwnd.is_invalid() && !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// Runs with the open window, unless it is busy with something that led here.
fn with<T>(f: impl FnOnce(&mut Ui) -> T) -> Option<T> {
    UI.with(|u| u.try_borrow_mut().ok()?.as_mut().map(|u| f(u)))
}

/// How far from its edge a window can be resized, in pixels.
fn border(hwnd: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = || ((l.0 & 0xffff) as i16 as f32, (l.0 >> 16 & 0xffff) as i16 as f32);
    let mouse = |change: &dyn Fn(&mut Input)| {
        with(|u| {
            u.input.x = point().0 / u.s.scale;
            u.input.y = point().1 / u.s.scale;
            u.input.inside = true;
            change(&mut u.input);
            u.redraw();
        });
    };
    // Every press and release gets its own picture, so quick clicks are never lost.
    let now = || _ = unsafe { UpdateWindow(hwnd) };
    unsafe {
        match msg {
            WM_PAINT => {
                let mut p = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut p);
                with(Ui::frame);
                let _ = EndPaint(hwnd, &p);
                // The picture itself asked for the next one.
                with(|u| u.again.then(|| u.redraw()));
            }
            WM_ERASEBKGND => return LRESULT(1),
            // The page reaches up to the window's edge; the other borders stay.
            WM_NCCALCSIZE if w.0 != 0 && WINDOW.get() == hwnd => {
                let r = &raw mut (*(l.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
                let top = (*r).top;
                let done = DefWindowProcW(hwnd, msg, w, l);
                (*r).top = top + if IsZoomed(hwnd).as_bool() { border(hwnd) } else { 0 };
                return done;
            }
            WM_NCHITTEST => {
                let is = DefWindowProcW(hwnd, msg, w, l);
                if is.0 != HTCLIENT as isize || with(|u| u.full.is_some()) == Some(true) {
                    return is;
                }
                let mut p = POINT { x: point().0 as i32, y: point().1 as i32 };
                let _ = ScreenToClient(hwnd, &mut p);
                if p.y < border(hwnd) && !IsZoomed(hwnd).as_bool() {
                    return LRESULT(HTTOP as isize);
                }
                let moves = with(|u| u.moves(p.x as f32 / u.s.scale, p.y as f32 / u.s.scale));
                return LRESULT(if moves == Some(true) { HTCAPTION } else { HTCLIENT } as isize);
            }
            WM_MOUSEMOVE => {
                let mut track =
                    TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut track);
                mouse(&|_| {});
            }
            WM_MOUSELEAVE => {
                _ = with(|u| {
                    u.input.inside = false;
                    u.redraw();
                })
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                now();
                SetCapture(hwnd);
                let _ = SetFocus(Some(hwnd));
                mouse(&|i| (i.pressed, i.double) = (true, msg == WM_LBUTTONDBLCLK));
                now();
            }
            WM_LBUTTONUP => {
                now();
                mouse(&|i| i.released = true);
                now();
                let _ = ReleaseCapture();
            }
            WM_MOUSEWHEEL => {
                _ = with(|u| {
                    u.input.wheel += (w.0 >> 16) as i16 as f32 / 120.0;
                    u.input.ctrl = w.0 & 8 != 0;
                    u.redraw();
                })
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let mine = with(|u| {
                    if u.capturing.is_some() {
                        u.capture_key(w.0 as u32);
                        return true;
                    }
                    u.input.key = Some(w.0 as u16);
                    u.input.ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                    u.input.shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                    u.redraw();
                    msg == WM_KEYDOWN
                });
                now();
                if mine != Some(true) {
                    return DefWindowProcW(hwnd, msg, w, l);
                }
            }
            WM_SETCURSOR if l.0 & 0xffff == HTCLIENT as isize => return LRESULT(1),
            WM_TIMER => _ = with(|u| u.tick(w.0)),
            WM_SIZE => {
                with(|u| {
                    if w.0 as u32 == SIZE_MINIMIZED {
                        u.pause();
                    } else if u.s.resize(u.s.scale).is_err() {
                        u.recover();
                    }
                    u.redraw();
                });
                now();
            }
            WM_FULL => {
                let style = GetWindowLongW(hwnd, GWL_STYLE);
                let frame = WS_OVERLAPPEDWINDOW.0 as i32;
                let mut now = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(hwnd, &mut now);
                let Some(old) = with(|u| match u.full.take() {
                    None => {
                        u.full = Some(now);
                        None
                    }
                    old => old,
                }) else {
                    return LRESULT(0);
                };
                if let Some(old) = old {
                    SetWindowLongW(hwnd, GWL_STYLE, style | frame);
                    let _ = SetWindowPlacement(hwnd, &old);
                    let same = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED;
                    let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, same);
                } else {
                    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                    let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
                    let r = info.rcMonitor;
                    SetWindowLongW(hwnd, GWL_STYLE, style & !frame);
                    let (w, h) = (r.right - r.left, r.bottom - r.top);
                    let _ = SetWindowPos(hwnd, None, r.left, r.top, w, h, SWP_NOZORDER | SWP_FRAMECHANGED);
                }
            }
            WM_DPICHANGED => {
                let r = *(l.0 as *const RECT);
                with(|u| u.s.scale = (w.0 & 0xffff) as f32 / 96.0);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            WM_ACTIVATE => {
                with(|u| {
                    if w.0 as u32 & 0xffff == WA_INACTIVE {
                        u.input.key = None;
                        if u.capturing.take().is_some() {
                            u.send("keys on");
                        }
                    } else {
                        u.covered = false;
                        u.send("refresh");
                        for i in 0..u.state.screens.len() {
                            u.pics.refresh(Pic::Screen(i));
                        }
                    }
                    u.redraw();
                });
            }
            WM_COMMAND | WM_CTLCOLOREDIT => {
                match with(|u| u.typed(msg, w, l)) {
                    Some(Some(r)) => {
                        with(|u| u.redraw());
                        return r;
                    }
                    // In the middle of a picture nobody can tell its colours, and it would stay white.
                    None if msg == WM_CTLCOLOREDIT => _ = InvalidateRect(Some(HWND(l.0 as _)), None, true),
                    _ => {}
                }
                return DefWindowProcW(hwnd, msg, w, l);
            }
            WM_GETMINMAXINFO => {
                let scale = GetDpiForSystem() as i32;
                (*(l.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: 960 * scale / 96, y: 660 * scale / 96 };
            }
            WM_DESTROY => {
                // Everything the window used goes with it.
                WINDOW.set(HWND::default());
                let old = UI.with(|u| u.borrow_mut().take());
                if old.is_some_and(|u| u.capturing.is_some()) {
                    let text = Box::into_raw(Box::new("keys on".to_string()));
                    let _ = PostMessageW(Some(HWND(MAIN.load(Relaxed) as _)), WM_UI, WPARAM(0), LPARAM(text as isize));
                }
                crate::editor::export::tidy();
            }
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
    }
    LRESULT(0)
}

type Later = Box<dyn FnOnce(&mut Ui) + Send>;

/// Does something with the window from any thread, if it is still open by then.
pub fn later(f: impl FnOnce(&mut Ui) + Send + 'static) {
    let f: *mut Later = Box::into_raw(Box::new(Box::new(f)));
    if unsafe { PostMessageW(Some(HWND(MAIN.load(Relaxed) as _)), WM_SCRIPT, WPARAM(0), LPARAM(f as isize)) }.is_err() {
        drop(unsafe { Box::from_raw(f) });
    }
}

/// Receives what `later` sent.
pub fn run(message: LPARAM) {
    let f = *unsafe { Box::from_raw(message.0 as *mut Later) };
    with(|u| {
        f(u);
        u.redraw();
    });
}

pub fn toast(text: &str) {
    with(|u| u.toast(text));
}

fn fills_screen(window: HWND, r: &RECT) -> bool {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let known = unsafe { GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() };
    let m = info.rcMonitor;
    known && r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
}

/// The window stays where it is but is not drawn while something fills its screen in front of it.
pub fn step_aside() {
    let ui = WINDOW.get();
    unsafe {
        if ui.is_invalid() {
            return;
        }
        let (front, mut r, mut mine) = (GetForegroundWindow(), RECT::default(), RECT::default());
        let _ = GetWindowRect(ui, &mut mine);
        let covered = front != ui
            && GetWindowRect(front, &mut r).is_ok()
            && r.left <= mine.left
            && r.top <= mine.top
            && r.right >= mine.right
            && r.bottom >= mine.bottom
            && fills_screen(front, &r);
        with(|u| {
            if std::mem::replace(&mut u.covered, covered) != covered {
                if covered { u.pause() } else { u.redraw() }
            }
        });
    }
}

/// Shows the app's current state in the window, if it is open.
pub fn push(app: &App) {
    if WINDOW.get().is_invalid() {
        return;
    }
    let c = &app.cfg;
    let screens = crate::record::screens::screens().into_iter().enumerate();
    let state = State {
        screens: screens
            .map(|(i, s)| {
                let on = app.captures.get(i).and_then(Option::as_ref);
                ScreenState {
                    primary: s.primary,
                    rect: s.rect,
                    save_key: c.hotkeys.get(i).copied().unwrap_or(Key::NONE),
                    record_key: c.record_keys.get(i).copied().unwrap_or(Key::NONE),
                    recording: on.and_then(|c| c.recording),
                    kept: on.filter(|_| app.keeps(i)).map(|c| c.kept.clone()),
                }
            })
            .collect(),
        cfg: c.clone(),
        game: app.game.clone(),
        taken: app.taken.clone(),
        free: free_space(&c.folder),
        clips: {
            // A file that is still growing is not ready to be played or edited.
            let growing: Vec<_> = app.captures.iter().flatten().filter(|c| c.recording.is_some()).map(|c| &c.file).collect();
            let mut list = clips(&c.folder);
            list.retain(|l| !growing.contains(&&c.folder.join(&l.name)));
            list
        },
        programs: programs(),
        mics: crate::record::audio::microphones(),
        cards: crate::record::card::list().into_iter().map(|c| c.name).collect(),
        sounds: crate::chime::own(),
        update: app.update.as_ref().map(|n| n.version.clone()),
        updating: app.updating,
    };
    with(|u| {
        u.state = state;
        u.dress();
        u.redraw();
    });
    reveal();
}

pub fn free_space(folder: &Path) -> Option<u64> {
    let mut free = 0;
    let existing = folder.ancestors().find(|p| p.exists())?;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(existing), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// Recordings in the folder, newest first.
fn clips(folder: &Path) -> Vec<Clip> {
    let mut list: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let time = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
            let name = e.file_name().into_string().ok()?;
            let (kind, screen) = describe(&name);
            let game = crate::games::of(&name).map(String::from);
            Some(Clip { name, time, size: m.len(), kind, screen, game })
        })
        .collect();
    list.sort_by_key(|c| std::cmp::Reverse(c.time));
    list
}

/// What the name of a file made by this program says about it.
pub fn describe(name: &str) -> (Kind, Option<u32>) {
    let screen = name.split("_screen").nth(1).and_then(|s| s.split(['_', '.', '-']).next()?.parse().ok());
    let kind = if name.contains("_edit") {
        Kind::Edited
    } else if name.contains("_replay") {
        Kind::Replay
    } else {
        Kind::Recording
    };
    (kind, screen)
}

/// Programs that have a visible window, to pick games from.
fn programs() -> Vec<(String, String)> {
    unsafe extern "system" fn add(h: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let (mut title, mut pid) = ([0u16; 200], 0);
            GetWindowThreadProcessId(h, Some(&mut pid));
            // Asking our own windows for their title waits until their threads answer.
            if pid == std::process::id() || !IsWindowVisible(h).as_bool() {
                return true.into();
            }
            let n = GetWindowTextW(h, &mut title) as usize;
            if n > 0 {
                (*(out.0 as *mut Vec<(u32, String)>)).push((pid, String::from_utf16_lossy(&title[..n])));
            }
        }
        true.into()
    }
    let mut windows: Vec<(u32, String)> = Vec::new();
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&mut windows as *mut _ as isize)) };
    let procs = crate::record::audio::processes();
    let mut list: Vec<(String, String)> = Vec::new();
    for (pid, title) in windows {
        let Some(p) = procs.iter().find(|p| p.0 == pid) else { continue };
        let system = ["explorer.exe", "TextInputHost.exe", "ApplicationFrameHost.exe", "SystemSettings.exe"];
        if !system.iter().any(|s| p.2.eq_ignore_ascii_case(s)) && !list.iter().any(|l| l.0 == p.2) {
            list.push((p.2.clone(), title));
        }
    }
    list
}

/// The full path of a recording, whose name must be a plain file name.
pub fn recording(folder: &Path, name: &str) -> Option<PathBuf> {
    let path = folder.join(name);
    (Path::new(name).file_name() == Some(name.as_ref()) && path.is_file()).then_some(path)
}

/// Paths one after the other, as Windows wants them.
fn listed(paths: &[PathBuf]) -> Vec<u16> {
    paths.iter().flat_map(|p| p.to_string_lossy().encode_utf16().chain([0]).collect::<Vec<_>>()).chain([0]).collect()
}

/// Puts files on the clipboard, so that Ctrl+V sends them in a chat.
pub fn copy_files(paths: &[PathBuf]) -> Result<()> {
    let list = listed(paths);
    let head = size_of::<DROPFILES>();
    unsafe {
        // Another program may be using it right now.
        let open = (0..10).any(|i| {
            std::thread::sleep(std::time::Duration::from_millis(i * 5));
            OpenClipboard(Some(WINDOW.get())).is_ok()
        });
        if !open {
            return Err(Error::from_thread());
        }
        let put = || -> Result<()> {
            let memory = GlobalAlloc(GMEM_MOVEABLE, head + list.len() * 2)?;
            let to = GlobalLock(memory) as *mut u8;
            (to as *mut DROPFILES).write_unaligned(DROPFILES { pFiles: head as u32, fWide: true.into(), ..Default::default() });
            std::ptr::copy_nonoverlapping(list.as_ptr() as *const u8, to.add(head), list.len() * 2);
            let _ = GlobalUnlock(memory);
            EmptyClipboard()?;
            SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(memory.0)))?;
            Ok(())
        };
        let done = put();
        let _ = CloseClipboard();
        done
    }
}

pub fn recycle(paths: &[PathBuf]) -> bool {
    // An empty list means something else to Windows.
    if paths.is_empty() {
        return false;
    }
    let from = listed(paths);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

pub fn pick_folder() -> Option<PathBuf> {
    pick(FOS_PICKFOLDERS, PCWSTR::null())
}

pub const PICTURES: PCWSTR = w!("*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp");
pub const SOUNDS: PCWSTR = w!("*.mp3;*.wav;*.m4a;*.aac;*.ogg;*.opus;*.flac;*.wma;*.mp4");
pub const MODELS: PCWSTR = w!("*.glb;*.vrm");

/// `kinds` is one of the lists above.
pub fn pick_file(kinds: PCWSTR) -> Option<PathBuf> {
    pick(FOS_FILEMUSTEXIST, kinds)
}

fn pick(what: FILEOPENDIALOGOPTIONS, kinds: PCWSTR) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        d.SetOptions(what | FOS_FORCEFILESYSTEM).ok()?;
        if what == FOS_FILEMUSTEXIST {
            d.SetFileTypes(&[Common::COMDLG_FILTERSPEC { pszName: kinds, pszSpec: kinds }]).ok()?;
        }
        d.Show(Some(WINDOW.get())).ok()?;
        let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        path.map(PathBuf::from)
    }
}

/// Where a volume stands on its slider.
fn place(volume: f32) -> f32 {
    if volume <= 1.0 { volume / 2.0 } else { (volume.log10() + 1.0) / 2.0 }
}

/// The volume at this place of its slider. The middle holds on a little.
fn gain(at: f32) -> f32 {
    let v = if (at - 0.5).abs() < 0.02 {
        1.0
    } else if at < 0.5 {
        at * 2.0
    } else {
        10f32.powf(at * 2.0 - 1.0)
    };
    (v * 20.0).round() / 20.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_and_their_places() {
        assert_eq!([0.0, 0.25, 0.49, 0.5, 0.51, 1.0].map(super::gain), [0.0, 0.5, 1.0, 1.0, 1.0, 10.0]);
        for v in [0.0, 0.4, 1.0, 1.25, 3.5, 10.0] {
            assert!((super::gain(super::place(v)) - v).abs() < 1e-3, "{v}");
        }
    }

    #[test]
    fn file_names_stay_in_the_folder() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(recording(here, "Cargo.toml").is_some());
        for bad in ["src/main.rs", "..", "", "C:\\Windows\\win.ini", "missing.mp4"] {
            assert!(recording(here, bad).is_none(), "{bad}");
        }
    }

    /// Run by itself, it replaces what is on the clipboard.
    #[test]
    #[ignore]
    fn files_can_be_pasted() {
        let files = [r"C:\some folder\لعبة_1.mp4", r"C:\b.mp4"].map(PathBuf::from);
        copy_files(&files).unwrap();
        unsafe {
            OpenClipboard(None).unwrap();
            let list = HDROP(GetClipboardData(CF_HDROP.0 as u32).unwrap().0);
            let mut name = [0u16; 300];
            assert_eq!(DragQueryFileW(list, u32::MAX, None), 2);
            for (i, file) in files.iter().enumerate() {
                let n = DragQueryFileW(list, i as u32, Some(&mut name)) as usize;
                assert_eq!(String::from_utf16_lossy(&name[..n]), file.display().to_string());
            }
            CloseClipboard().unwrap();
        }
    }

    #[test]
    fn names_tell_what_a_clip_is() {
        assert!(describe("2026-12-25_10-00-00_screen2.mp4") == (Kind::Recording, Some(2)));
        assert!(describe("2026-12-25_10-00-00_screen1_replay-2.mp4") == (Kind::Replay, Some(1)));
        assert!(describe("2026-12-25_10-00-00_screen1_replay_edit3.mp4") == (Kind::Edited, Some(1)));
        assert!(describe("holiday.mp4") == (Kind::Recording, None));
    }
}
