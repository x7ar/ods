//! Draws the layers, on a recorded picture as well as on the page where they are arranged.
use crate::record::audio;
use crate::studio::figure::{Figure, Pose};
use crate::studio::hide::Watcher;
use crate::studio::model::{self, Act, Body};
use crate::studio::music::{self, Song};
use crate::studio::tape::{self, Tape};
use crate::studio::window::{self, Window};
use crate::studio::{INKS, Kind, Layer, OWN, PULSE, TO_LEFT, TO_RIGHT, TYPED, camera, colour, pad};
use crate::ui::gfx::*;
use crate::ui::pictures::{Pixels, decode};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::Graphics::Imaging::GUID_WICPixelFormat32bppPBGRA;
use windows::Win32::System::Time::FileTimeToSystemTime;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

/// Which keys are shown.
pub const BOARD_AND_MOUSE: u32 = 0;
pub const BOARD: u32 = 1;
pub const MOUSE: u32 = 2;
pub const LATEST: u32 = 3;

/// The camera's shapes.
pub const ROUND: u32 = 0;
pub const WIDE: u32 = 1;

/// The looks of a text.
pub const OUTLINED: u32 = 0;
pub const BOXED: u32 = 1;

/// The looks of a song. The first one is a card.
pub const STRIP: u32 = 1;
pub const COVER: u32 = 2;

/// What a clock shows, times three, plus the look of a text.
pub const SECONDS: u32 = 1;
pub const DATE: u32 = 2;

/// A shape that is only a line around its place.
pub const HOLLOW: u32 = 1;

/// The buttons that move a figure's other hand.
pub const CLICKS: [u16; 3] = [0x01, 0x02, 0x04];

const KEY: f32 = 56.0;
const GAP: f32 = 6.0;
/// Rows of a keyboard's left part: name, code, width.
const ROWS: [&[(&str, u16, f32)]; 5] = [
    &[("Esc", 0x1b, 56.0), ("1", 0x31, KEY), ("2", 0x32, KEY), ("3", 0x33, KEY), ("4", 0x34, KEY), ("5", 0x35, KEY)],
    &[("Tab", 0x09, 72.0), ("Q", 0x51, KEY), ("W", 0x57, KEY), ("E", 0x45, KEY), ("R", 0x52, KEY), ("T", 0x54, KEY)],
    &[("Caps", 0x14, 86.0), ("A", 0x41, KEY), ("S", 0x53, KEY), ("D", 0x44, KEY), ("F", 0x46, KEY), ("G", 0x47, KEY)],
    &[("Shift", 0xa0, 112.0), ("Z", 0x5a, KEY), ("X", 0x58, KEY), ("C", 0x43, KEY), ("V", 0x56, KEY)],
    &[("Ctrl", 0xa2, 72.0), ("Alt", 0xa4, 62.0), ("Space", 0x20, 220.0)],
];

/// Keys whose names say more than their letters.
const NAMES: [(u16, &str); 27] = [
    (0x01, "🖱 L"),
    (0x02, "🖱 R"),
    (0x04, "🖱 M"),
    (0x05, "🖱 4"),
    (0x06, "🖱 5"),
    (0x08, "⌫"),
    (0x09, "Tab"),
    (0x0d, "Enter"),
    (0x14, "Caps"),
    (0x1b, "Esc"),
    (0x20, "Space"),
    (0x21, "PgUp"),
    (0x22, "PgDn"),
    (0x23, "End"),
    (0x24, "Home"),
    (0x25, "←"),
    (0x26, "↑"),
    (0x27, "→"),
    (0x28, "↓"),
    (0x2c, "PrtSc"),
    (0x2d, "Ins"),
    (0x2e, "Del"),
    (0x5b, "Win"),
    (0xa0, "Shift"),
    (0xa1, "Shift"),
    (0xa2, "Ctrl"),
    (0xa4, "Alt"),
];

fn name(code: u16) -> Option<String> {
    if let Some(n) = NAMES.iter().find(|n| n.0 == code) {
        return Some(n.1.into());
    }
    match code {
        0x30..=0x39 | 0x41..=0x5a => Some((code as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Num {}", code - 0x60)),
        0x70..=0x87 => Some(format!("F{}", code - 0x6f)),
        0xba..=0xc0 | 0xdb..=0xde => {
            let c = unsafe { MapVirtualKeyW(code as u32, MAPVK_VK_TO_CHAR) } & 0xffff;
            char::from_u32(c).filter(|c| !c.is_control()).map(String::from)
        }
        _ => None,
    }
}

/// The keys that a layer shows.
pub fn codes(l: &Layer) -> Vec<u16> {
    match l.kind {
        Kind::Keys => keys(l.style),
        Kind::Pad => pad::CODES.collect(),
        _ => vec![],
    }
}

fn keys(style: u32) -> Vec<u16> {
    let board = ROWS.iter().flat_map(|r| r.iter().map(|k| k.1));
    let mouse = [0x01, 0x02, 0x04, 0x05, 0x06];
    match style {
        BOARD => board.collect(),
        MOUSE => mouse.to_vec(),
        BOARD_AND_MOUSE => board.chain(mouse).collect(),
        _ => (0x01..=0xde).filter(|c| !matches!(c, 0x03 | 0x10..=0x12) && !pad::CODES.contains(c)).collect(),
    }
}

/// Whether any key is held that belongs to writing or playing.
pub fn typing() -> bool {
    (0x20..=0x5au16).chain([0x09, 0x0d, 0x08, 0xa0, 0xa2]).any(pressed)
}

/// What a clock says at a local time. The hour has always two digits, so its width stays.
fn clock(wall: i64, style: u32) -> String {
    let file = windows::Win32::Foundation::FILETIME { dwLowDateTime: wall as u32, dwHighDateTime: (wall >> 32) as u32 };
    let mut t = Default::default();
    let _ = unsafe { FileTimeToSystemTime(&file, &mut t) };
    let (hour, half) = ((t.wHour + 11) % 12 + 1, if t.wHour < 12 { "AM" } else { "PM" });
    match style / 3 {
        SECONDS => format!("{hour:02}:{:02}:{:02} {half}", t.wMinute, t.wSecond),
        DATE => format!("{:04}/{:02}/{:02}  {hour:02}:{:02} {half}", t.wYear, t.wMonth, t.wDay, t.wMinute),
        _ => format!("{hour:02}:{:02} {half}", t.wMinute),
    }
}

pub fn pressed(code: u16) -> bool {
    if pad::CODES.contains(&code) {
        return pad::now().is_some_and(|p| p.down(code));
    }
    // Asking for the state now needs no hook, which would slow every key press of a game down.
    unsafe { GetAsyncKeyState(code as i32) as u16 & 0x8000 != 0 }
}

/// For what is written on something of this colour.
fn on(c: Color) -> Color {
    rgb(if dark(c) { 0xf1f2f6 } else { 0x14151b })
}

/// Width by height that a layer keeps, whatever its size.
fn shape(l: &Layer) -> f32 {
    if let Some(r) = l.ratio.filter(|_| l.free()) {
        return r;
    }
    match (l.kind, l.style) {
        (Kind::Shape | Kind::Blur | Kind::Window, _) => 16.0 / 9.0,
        (Kind::Camera, WIDE) => 16.0 / 9.0,
        (Kind::Keys, BOARD_AND_MOUSE) => 590.0 / 304.0,
        (Kind::Keys, BOARD) => 400.0 / 304.0,
        (Kind::Keys, MOUSE) => 150.0 / 230.0,
        (Kind::Keys, _) => 590.0 / 70.0,
        (Kind::Pad, _) => 400.0 / 284.0,
        (Kind::Music, STRIP) => 440.0 / 64.0,
        (Kind::Music, COVER) => 300.0 / 392.0,
        (Kind::Music, _) => 440.0 / 132.0,
        _ => 1.0,
    }
}

/// A picture that moves: its size, how long one of its pictures is shown, and all of them.
type Reel = (u32, u32, f32, Vec<Vec<u8>>);
type Moving = Arc<OnceLock<Option<Reel>>>;

enum Image {
    Still(Option<ID2D1Bitmap>),
    Moving(Moving, Option<ID2D1Bitmap>, usize),
}

/// The box of a layer that is turned around its middle.
pub fn turned(r: Rect, degrees: f32) -> Rect {
    let (sin, cos) = degrees.to_radians().sin_cos();
    r.middle(r.w * cos.abs() + r.h * sin.abs(), r.w * sin.abs() + r.h * cos.abs())
}

pub struct Painter {
    device: ID3D11Device,
    context: ID2D1DeviceContext,
    canvas: Canvas,
    begin: Instant,
    /// The time of the picture that is drawn, and since the one before it.
    now: f32,
    step: f32,
    figure: Option<(Figure, ID2D1Bitmap1)>,
    /// Figures from files; the inner nothing means the graphics card would not take one.
    models: HashMap<String, (Arc<model::Slot>, Option<Option<(Body, ID2D1Bitmap1)>>)>,
    music: Option<Arc<music::Feed>>,
    /// The cover of the song as it was last made into a bitmap.
    cover: Option<(Arc<Pixels>, ID2D1Bitmap)>,
    /// They are being arranged, so what would be hidden now is shown as well.
    pub arranging: bool,
    /// A finished clip whose layers are drawn, and the time in it. Otherwise it is about what happens now.
    pub tape: Option<(Arc<Tape>, f64)>,
    /// Wait for files instead of leaving them out at first.
    pub patient: bool,
    images: HashMap<String, Image>,
    windows: HashMap<String, (Option<Window>, Instant, Option<ID2D1Bitmap>)>,
    /// Finds hidden programs on a whole screen that is shown as a layer.
    watcher: Option<(Vec<String>, Watcher)>,
    cameras: HashMap<String, (Option<Arc<camera::Feed>>, u64, Option<ID2D1Bitmap>)>,
    /// How much each key glows.
    glow: HashMap<u16, f32>,
    /// Keys pressed lately, and whether each one is still down.
    latest: VecDeque<(u16, f32, bool)>,
    voice: f32,
    look: [f32; 2],
    left: f32,
    right: f32,
}

impl Painter {
    pub fn new(device: &ID3D11Device, context: &ID2D1DeviceContext) -> Result<Painter> {
        let now = Instant::now();
        Ok(Painter {
            device: device.clone(),
            context: context.clone(),
            canvas: Canvas::new(context.cast()?)?,
            begin: now,
            now: 0.0,
            step: 0.0,
            figure: None,
            models: HashMap::new(),
            music: None,
            cover: None,
            arranging: false,
            tape: None,
            patient: false,
            images: HashMap::new(),
            windows: HashMap::new(),
            watcher: None,
            cameras: HashMap::new(),
            glow: HashMap::new(),
            latest: VecDeque::new(),
            voice: 0.0,
            look: [0.0; 2],
            left: 0.0,
            right: 0.0,
        })
    }

    /// Draws the layers in this order and returns the box of each.
    pub fn draw(&mut self, area: Rect, layers: &[&Layer]) -> Vec<Rect> {
        self.begin(layers);
        layers.iter().map(|l| self.layer(area, l)).collect()
    }

    /// A new picture with these layers begins.
    pub fn begin(&mut self, layers: &[&Layer]) {
        let now = self.tape.as_ref().map_or_else(|| self.begin.elapsed().as_secs_f32(), |t| t.1 as f32);
        let step = now - self.now;
        // After a jump in a clip nothing glides over from where it was.
        self.step = if self.tape.is_none() {
            step.min(0.2)
        } else if (0.0..0.5).contains(&step) {
            step
        } else {
            60.0
        };
        if self.step == 60.0 {
            self.latest.clear();
        }
        self.now = now;
        self.cameras.retain(|name, _| layers.iter().any(|l| l.kind == Kind::Camera && l.text == *name));
        self.models.retain(|path, _| layers.iter().any(|l| l.kind == Kind::Figure && l.style >= OWN && l.text == *path));
        if !layers.iter().any(|l| l.kind == Kind::Music) {
            (self.music, self.cover) = (None, None);
        }
        self.windows.retain(|name, _| layers.iter().any(|l| l.kind == Kind::Window && l.text == *name));
    }

    /// Makes parts of a picture unreadable. `behind` is that picture, which fills `area`.
    pub fn blur(&self, area: Rect, layers: &[&Layer], behind: &ID2D1Bitmap) {
        for l in layers.iter().filter(|l| l.kind == Kind::Blur) {
            let r = place(area, l, shape(l));
            let size = unsafe { behind.GetSize() };
            let (sx, sy) = (area.w / size.width, area.h / size.height);
            let part = Rect::new((r.x - area.x) / sx, (r.y - area.y) / sy, r.w / sx, r.h / sy);
            // Even the weakest leaves nothing of a small text.
            let far = size.width * (0.006 + 0.03 * l.speed);
            let draw = || -> Result<()> {
                unsafe {
                    let made = self.context.CreateEffect(&CLSID_D2D1GaussianBlur)?;
                    made.SetInput(0, behind, true);
                    let set = |k: i32, v: [u8; 4]| made.SetValue(k as u32, D2D1_PROPERTY_TYPE_UNKNOWN, &v);
                    set(D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0, far.to_le_bytes())?;
                    set(D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0, D2D1_BORDER_MODE_HARD.0.to_le_bytes())?;
                    let mut before = Matrix3x2::identity();
                    self.context.GetTransform(&mut before);
                    let to = Matrix3x2 { M11: sx, M22: sy, M31: area.x, M32: area.y, ..Matrix3x2::identity() };
                    self.canvas.round_clip(r, l.round.unwrap_or(0.0) * r.w.min(r.h) / 2.0);
                    self.context.SetTransform(&(to * before));
                    let at = Vector2 { X: part.x, Y: part.y };
                    let how = (D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                    self.context.DrawImage(&made.GetOutput()?, Some(&at), Some(&part.d2d()), how.0, how.1);
                    self.context.SetTransform(&before);
                    self.canvas.unround();
                    Ok(())
                }
            };
            // What should not be seen is covered instead, if this does not work.
            if draw().is_err() {
                self.canvas.fill(r, 0.0, rgb(0x16171c));
            }
        }
    }

    /// Something that must not be seen.
    pub fn cover(&self, r: Rect) {
        self.canvas.fill(r, 0.0, rgb(0x16171c));
        if r.w > 90.0 && r.h > 60.0 {
            let size = (r.h * 0.2).clamp(18.0, 54.0);
            self.canvas.icon(r, '\u{ed1a}', size, rgb(0x4a4d58));
        }
    }

    fn ease(&self, now: f32, to: f32, speed: f32) -> f32 {
        now + (to - now) * (1.0 - (-self.step * speed).exp())
    }

    /// Draws one layer and returns its box as it is before it is turned.
    pub fn layer(&mut self, area: Rect, l: &Layer) -> Rect {
        let text = match l.kind {
            Kind::Clock => clock(self.tape.as_ref().map_or_else(tape::wall, |t| t.0.wall + (t.1 * 1e7) as i64), l.style),
            _ => l.text.clone(),
        };
        let words = matches!(l.kind, Kind::Text | Kind::Clock);
        let image = match l.kind {
            Kind::Image => self.image(&l.text),
            Kind::Window => self.window(&l.text),
            _ => None,
        };
        let r = if words {
            self.text_box(area, l, &text)
        } else {
            let own = image.as_ref().filter(|_| l.ratio.is_none()).map(|b| unsafe { b.GetSize() });
            place(area, l, own.map_or(shape(l), |s| s.width / s.height.max(1.0)))
        };
        let mut before = Matrix3x2::identity();
        unsafe { self.canvas.rt.GetTransform(&mut before) };
        if l.turn != 0.0 {
            let (sin, cos) = l.turn.to_radians().sin_cos();
            let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            let turn = Matrix3x2 { M11: cos, M12: sin, M21: -sin, M22: cos, M31: x - cos * x + sin * y, M32: y - sin * x - cos * y };
            unsafe { self.canvas.rt.SetTransform(&(turn * before)) };
        }
        if l.alpha < 1.0 {
            self.canvas.veil(l.alpha);
        }
        self.inside(area, r, l, &text, image);
        if l.alpha < 1.0 {
            self.canvas.unround();
        }
        unsafe { self.canvas.rt.SetTransform(&before) };
        r
    }

    fn inside(&mut self, area: Rect, r: Rect, l: &Layer, text: &str, image: Option<ID2D1Bitmap>) {
        let small = r.w.min(r.h) / 2.0;
        let ink = rgb(colour(l.ink, &INKS));
        let edge = l.edge * 0.08 * small;
        match l.kind {
            Kind::Image | Kind::Window => match image {
                Some(b) => {
                    let radius = l.round.unwrap_or(0.0) * small;
                    self.canvas.image(r, radius, &b);
                    if l.kind == Kind::Window {
                        self.hide(r, radius, &l.text);
                    }
                    if l.edge > 0.0 {
                        self.canvas.frame(r, radius, edge.max(1.0), ink);
                    }
                }
                // A window that is closed leaves nothing behind in recordings.
                None if l.kind == Kind::Window && !self.arranging => {}
                None => self.empty(r, if l.kind == Kind::Window { '\u{e737}' } else { '\u{eb9f}' }),
            },
            Kind::Shape => {
                let radius = l.round.unwrap_or(0.0) * small;
                if l.style == HOLLOW {
                    self.canvas.frame(r, radius, (0.2 * small * l.edge.max(0.05)).max(1.0), ink);
                } else {
                    self.canvas.fill(r, radius, ink);
                }
            }
            // Drawn with the picture behind it.
            Kind::Blur => {}
            Kind::Camera => self.camera(r, l),
            Kind::Keys => self.keys(r, l.style, ink),
            Kind::Pad => self.pad(r, l.style, ink),
            Kind::Figure => self.figure(r, l),
            Kind::Music => self.song(r, l.style),
            Kind::Text | Kind::Clock => self.text(area, r, l, text),
        }
    }

    fn empty(&self, r: Rect, icon: char) {
        self.canvas.fill(r, r.h * 0.1, fade(rgb(0x1c1e26), 0.85));
        self.canvas.icon(r, icon, r.h * 0.3, rgb(0x8a8f9e));
    }

    // ---- Text ----

    fn text_box(&self, area: Rect, l: &Layer, text: &str) -> Rect {
        let px = l.size * area.h;
        // Digits differ a little in width, which should not make a clock tremble.
        let same: String = text.chars().map(|c| if l.kind == Kind::Clock && c.is_ascii_digit() { '0' } else { c }).collect();
        let (w, h) = self.canvas.measure(&same, font(px).heavy(), 1e5);
        let at = Rect::new(area.x + l.x * area.w, area.y + l.y * area.h, 0.0, 0.0);
        let all = at.middle(w + px * 0.8, h + px * 0.25);
        if l.motion == TO_LEFT || l.motion == TO_RIGHT { Rect { x: area.x, w: area.w, ..all } } else { all }
    }

    fn text(&self, area: Rect, all: Rect, l: &Layer, text: &str) {
        let time = self.now;
        let c = &self.canvas;
        let px = l.size * area.h;
        let f = font(px).heavy();
        let (w, h) = c.measure(text, f, 1e5);
        let at = Rect::new(area.x + l.x * area.w, area.y + l.y * area.h, 0.0, 0.0);
        let (words, mut ink) = (at.middle(w + 2.0, h), rgb(colour(l.ink, &INKS)));
        let look = l.style % 3;
        let other = rgb(if dark(ink) { 0xffffff } else { 0x0c0d11 });
        let runs = l.motion == TO_LEFT || l.motion == TO_RIGHT;
        let back = if look == BOXED { 0.78 } else { 0.0 };
        if back > 0.0 {
            c.fill(all, if runs { 0.0 } else { px * 0.28 }, fade(other, back));
        }
        if l.motion == PULSE {
            ink = fade(ink, 0.62 + 0.38 * (time * (1.0 + 6.0 * l.speed)).sin());
        }
        let mut text = text.to_string();
        if l.motion == TYPED {
            // Letter by letter, a rest, and again.
            let letters = text.chars().count();
            let n = (time * (3.0 + 27.0 * l.speed)) as usize % (letters + (4.0 * (3.0 + 27.0 * l.speed)) as usize);
            text = text.chars().take(n).collect();
        }
        let Ok(made) = c.layout(&text, f, if is_arabic(&l.text) { Side::Right } else { Side::Left }, words.w, words.h) else { return };
        let say = |x: f32| {
            if look == OUTLINED {
                for i in 0..12 {
                    let (sin, cos) = (i as f32 * std::f32::consts::TAU / 12.0).sin_cos();
                    c.place(&made, x + cos * px * 0.055, words.y + sin * px * 0.055, fade(other, ink.a * 0.9));
                }
            }
            c.place(&made, x, words.y, ink);
        };
        if runs {
            // As many copies as fill the line, so it never runs empty.
            let every = words.w + px * 2.2;
            let gone = (time * area.w * (0.02 + 0.28 * l.speed)) % every;
            let mut x = area.x - every + if l.motion == TO_LEFT { every - gone } else { gone };
            c.clip(all);
            while x < area.end() {
                say(x);
                x += every;
            }
            c.unclip();
        } else {
            say(words.x);
        }
    }

    // ---- Pictures ----

    fn image(&mut self, path: &str) -> Option<ID2D1Bitmap> {
        let time = self.now;
        if path.to_lowercase().ends_with(".gif") {
            let slot = self.images.entry(path.into()).or_insert_with(|| {
                let (slot, file) = (Moving::default(), path.to_string());
                let fill = slot.clone();
                std::thread::spawn(move || fill.set(crate::editor::export::reel(&file)));
                Image::Moving(slot, None, usize::MAX)
            });
            let Image::Moving(slot, bitmap, shown) = slot else { return None };
            let reel = if self.patient { Some(slot.wait()) } else { slot.get() };
            let (w, h, each, list) = reel?.as_ref()?;
            let at = (time / each) as usize % list.len();
            if *shown != at {
                match bitmap {
                    Some(b) => _ = unsafe { b.CopyFromMemory(None, list[at].as_ptr() as _, w * 4) },
                    None => *bitmap = self.canvas.bitmap(*w, *h, &list[at]).ok(),
                }
                *shown = at;
            }
            return bitmap.clone();
        }
        if let Some(Image::Still(b)) = self.images.get(path) {
            return b.clone();
        }
        // Never larger than a screen could show.
        let load = || -> Result<ID2D1Bitmap> {
            let (w, h, pixels) = decode(&std::fs::read(path)?, 2048, &GUID_WICPixelFormat32bppPBGRA)?;
            self.canvas.bitmap(w, h, &pixels)
        };
        let made = if path.is_empty() { None } else { load().inspect_err(|e| crate::log(&format!("{path}: {e}"))).ok() };
        self.images.insert(path.into(), Image::Still(made.clone()));
        made
    }

    /// The newest picture of a window, which is looked for until it is there.
    fn window(&mut self, name: &str) -> Option<ID2D1Bitmap> {
        // Programs that must not be seen are not shown this way either.
        if name.is_empty() || crate::studio::now().hidden.iter().any(|h| h.eq_ignore_ascii_case(name)) {
            return None;
        }
        let device = &self.device;
        let (window, tried, bitmap) = self.windows.entry(name.into()).or_insert_with(|| (None, Instant::now() - TRY, None));
        if tried.elapsed() >= TRY {
            *tried = Instant::now();
            if !window.as_ref().is_some_and(Window::there) {
                (*window, *bitmap) = (Window::open(device, name).ok(), None);
            }
        }
        if let Some(t) = window.as_mut().and_then(Window::next)
            && let Ok(b) = over(&self.context, &t, D2D1_ALPHA_MODE_IGNORE)
        {
            *bitmap = b.cast().ok();
        }
        bitmap.clone()
    }

    /// Covers hidden programs on the picture of a whole screen.
    fn hide(&mut self, r: Rect, radius: f32, name: &str) {
        let hidden = &crate::studio::now().hidden;
        let Some(screen) = window::screen(name).filter(|_| !hidden.is_empty()) else { return };
        if self.watcher.as_ref().is_none_or(|w| w.0 != *hidden) {
            self.watcher = Some((hidden.clone(), Watcher::new(hidden)));
        }
        let s = screen.rect;
        let (w, h) = ((s.right - s.left).max(1) as f32, (s.bottom - s.top).max(1) as f32);
        // As `image` places the picture.
        let k = (r.w / w).max(r.h / h);
        let all = r.middle(w * k, h * k);
        let boxes = self.watcher.as_mut().map(|w| w.1.look()).unwrap_or_default();
        self.canvas.round_clip(r, radius);
        for b in boxes {
            let at = |v: i32, from: i32| (v - from) as f32 * k;
            let b = Rect::new(all.x + at(b[0], s.left), all.y + at(b[1], s.top), at(b[2], b[0]), at(b[3], b[1])).both(r);
            if b.w > 0.0 && b.h > 0.0 {
                self.cover(b);
            }
        }
        self.canvas.unround();
    }

    fn camera(&mut self, r: Rect, l: &Layer) {
        let live = self.tape.is_none();
        let new = || (live.then(|| camera::open(&l.text)), 0, None);
        let (feed, seen, bitmap) = self.cameras.entry(l.text.clone()).or_insert_with(new);
        let mut show = |w: u32, h: u32, pixels: &[u8]| {
            let size = bitmap.as_ref().map(|b| unsafe { b.GetPixelSize() });
            if size.is_none_or(|s| (s.width, s.height) != (w, h)) {
                let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE };
                let how = D2D1_BITMAP_PROPERTIES { pixelFormat: format, dpiX: 96.0, dpiY: 96.0 };
                *bitmap = unsafe { self.canvas.rt.CreateBitmap(D2D_SIZE_U { width: w, height: h }, None, 0, &how) }.ok();
            }
            if let Some(b) = bitmap.as_ref() {
                let _ = unsafe { b.CopyFromMemory(None, pixels.as_ptr() as _, w * 4) };
            }
        };
        if let Some((tape, t)) = &self.tape {
            if let Some(at) = tape.shot(&l.text, *t).filter(|at| *at as u64 + 1 != *seen) {
                *seen = at as u64 + 1;
                if let Some((w, h, pixels)) = tape.picture(&l.text, at) {
                    show(w, h, &pixels);
                }
            }
        } else if let Some(feed) = feed {
            let p = feed.picture.lock().unwrap();
            if p.count != 0 && *seen != p.count {
                show(p.w, p.h, &p.pixels);
            }
            if p.count == 0 {
                *bitmap = None;
            }
            *seen = p.count;
        }
        let usual = if l.style == ROUND { 1.0 } else { 0.18 };
        let radius = l.round.unwrap_or(usual) * r.w.min(r.h) / 2.0;
        let Some(b) = bitmap.clone() else {
            self.canvas.fill(r, radius, fade(rgb(0x1c1e26), 0.92));
            return self.canvas.icon(r, '\u{e722}', r.h * 0.28, rgb(0x8a8f9e));
        };
        if l.mirror {
            let middle = r.x + r.w / 2.0;
            let turned = Matrix3x2 { M11: -1.0, M31: middle * 2.0, ..Matrix3x2::identity() };
            let mut before = Matrix3x2::identity();
            unsafe {
                self.canvas.rt.GetTransform(&mut before);
                self.canvas.rt.SetTransform(&(turned * before));
                self.canvas.image(r, radius, &b);
                self.canvas.rt.SetTransform(&before);
            }
        } else {
            self.canvas.image(r, radius, &b);
        }
        if l.edge == 0.0 {
            return;
        }
        self.canvas.frame(r, radius, (r.w * 0.04 * l.edge).max(1.0), fade(rgb(colour(l.ink, &INKS)), 0.95));
    }

    // ---- Keys ----

    fn down(&self, code: u16) -> bool {
        match &self.tape {
            Some((tape, t)) => tape.down(code, *t),
            None => pressed(code),
        }
    }

    fn lit(&mut self, code: u16) -> f32 {
        let is = self.down(code) as u8 as f32;
        let now = self.glow.get(&code).copied().unwrap_or(0.0);
        // At once when it is pressed, and softly when it is let go.
        let next = if is > now { 1.0 } else { self.ease(now, is, 14.0) };
        self.glow.insert(code, next);
        next
    }

    fn key(&self, r: Rect, u: f32, text: &str, t: f32, ink: Color) {
        let c = &self.canvas;
        let r = Rect { y: r.y + t * 2.5 * u, ..r };
        c.fill(r, 11.0 * u, blend(fade(rgb(0x14151b), 0.72), ink, t));
        c.frame(r, 11.0 * u, 2.0 * u, fade(rgb(0xffffff), 0.22 + 0.5 * t));
        let size = if text.chars().count() > 1 { 17.0 } else { 24.0 };
        c.text(r, text, font(size * u).bold(), Side::Center, blend(rgb(0xf1f2f6), on(ink), t));
    }

    fn keys(&mut self, r: Rect, style: u32, ink: Color) {
        let u = r.h / [304.0, 304.0, 230.0, 70.0][style.min(3) as usize];
        if style == LATEST {
            return self.chips(r, u, ink);
        }
        if style != MOUSE {
            for (i, row) in ROWS.iter().enumerate() {
                let mut x = r.x;
                for (name, code, w) in *row {
                    let t = self.lit(*code);
                    self.key(Rect::new(x, r.y + i as f32 * (KEY + GAP) * u, w * u, KEY * u), u, name, t, ink);
                    x += (w + GAP) * u;
                }
            }
        }
        if style != BOARD {
            self.mouse(Rect::new(r.end() - 150.0 * u, r.y + (r.h - 230.0 * u) / 2.0, 150.0 * u, 230.0 * u), u, ink);
        }
    }

    /// A controller of no particular make. Its letters come with the sticks where Xbox has them, its
    /// signs with those of PlayStation.
    fn pad(&mut self, r: Rect, style: u32, ink: Color) {
        let axes = match &self.tape {
            Some((tape, t)) => tape.sticks(*t),
            None => pad::now().unwrap_or_default().axes,
        };
        let lit: HashMap<u16, f32> = pad::CODES.map(|c| (c, self.lit(c))).collect();
        let lit = |key: VIRTUAL_KEY| lit[&key.0];
        let c = &self.canvas;
        let u = r.w / 400.0;
        let at = |x: f32, y: f32| (r.x + x * u, r.y + y * u);
        let boxed = |x: f32, y: f32, w: f32, h: f32| Rect::new(r.x + x * u, r.y + y * u, w * u, h * u);
        let (dark, white, off) = (fade(rgb(0x14151b), 0.78), rgb(0xffffff), rgb(0x3a3d49));
        let line = fade(white, 0.3);
        let shoulders =
            [(60.0, axes[4], VK_GAMEPAD_LEFT_SHOULDER, ["LT", "L2"]), (264.0, axes[5], VK_GAMEPAD_RIGHT_SHOULDER, ["RT", "R2"])];
        for (x, pulled, key, names) in shoulders {
            // It fills from below, as far as it is pulled.
            let trigger = boxed(x + 6.0, 1.0, 64.0, 34.0);
            c.fill(trigger, 10.0 * u, dark);
            c.clip(Rect { y: trigger.foot() - trigger.h * pulled, h: trigger.h * pulled, ..trigger });
            c.fill(trigger, 10.0 * u, ink);
            c.unclip();
            c.frame(trigger, 10.0 * u, 2.0 * u, line);
            let name = names[(style != 0) as usize];
            c.text(trigger, name, font(14.0 * u).bold(), Side::Center, blend(rgb(0xf1f2f6), on(ink), (pulled > 0.5) as u8 as f32));
            let bumper = boxed(x, 40.0, 76.0, 16.0);
            c.fill(bumper, 8.0 * u, blend(dark, ink, lit(key)));
            c.frame(bumper, 8.0 * u, 2.0 * u, line);
        }
        let right = [
            [(170.0, 57.0), (230.0, 57.0), (290.0, 57.0)],
            [(345.0, 57.0), (362.0, 84.0), (372.0, 120.0)],
            [(384.0, 160.0), (399.0, 205.0), (397.0, 236.0)],
            [(394.0, 280.0), (360.0, 292.0), (336.0, 264.0)],
            [(318.0, 243.0), (304.0, 217.0), (280.0, 214.0)],
            [(230.0, 214.0), (170.0, 214.0), (120.0, 214.0)],
        ];
        // The left side is the right one in a mirror, drawn backwards.
        let mirror = |p: (f32, f32)| (400.0 - p.0, p.1);
        let left = (1..5).rev().map(|i| [right[i][1], right[i][0], right[i - 1][2]].map(mirror));
        let curves: Vec<_> = right.into_iter().chain(left).map(|c| c.map(|p| at(p.0, p.1))).collect();
        c.shape(at(110.0, 57.0), &curves, dark, 2.5 * u, line);

        for (x, key) in [(168.0, VK_GAMEPAD_VIEW), (208.0, VK_GAMEPAD_MENU)] {
            c.fill(boxed(x, 92.0, 24.0, 11.0), 6.0 * u, blend(off, ink, lit(key)));
        }
        let (cross, stick) = if style == 0 { ((146.0, 172.0), (92.0, 112.0)) } else { ((92.0, 112.0), (146.0, 172.0)) };
        let arms = [
            (0.0, -1.0, VK_GAMEPAD_DPAD_UP),
            (0.0, 1.0, VK_GAMEPAD_DPAD_DOWN),
            (-1.0, 0.0, VK_GAMEPAD_DPAD_LEFT),
            (1.0, 0.0, VK_GAMEPAD_DPAD_RIGHT),
        ];
        c.fill(boxed(cross.0 - 8.0, cross.1 - 8.0, 16.0, 16.0), 0.0, off);
        for (x, y, key) in arms {
            let arm = boxed(cross.0 + x * 18.0 - 9.0, cross.1 + y * 18.0 - 9.0, 18.0, 18.0);
            c.fill(arm, 4.0 * u, blend(off, ink, lit(key)));
        }
        let sticks = [
            (stick, axes[0], axes[1], VK_GAMEPAD_LEFT_THUMBSTICK_BUTTON),
            ((254.0, 172.0), axes[2], axes[3], VK_GAMEPAD_RIGHT_THUMBSTICK_BUTTON),
        ];
        for (place, x, y, key) in sticks {
            let (mx, my) = at(place.0, place.1);
            c.circle(mx, my, 28.0 * u, fade(rgb(0x000000), 0.45));
            c.frame(boxed(place.0 - 28.0, place.1 - 28.0, 56.0, 56.0), 28.0 * u, 2.0 * u, line);
            let far = x.hypot(y).min(1.0);
            // Its corners reach further than the round hole does.
            let k = 11.0 * u * if far > 0.0 { far / x.hypot(y) } else { 0.0 };
            let (px, py) = (mx + x * k, my - y * k);
            c.circle(px, py, 19.0 * u, blend(blend(off, ink, far * 0.45), ink, lit(key)));
            c.circle(px, py, 12.0 * u, fade(rgb(0x000000), 0.22));
        }
        let buttons =
            [(0.0, 1.0, VK_GAMEPAD_A, "A"), (1.0, 0.0, VK_GAMEPAD_B, "B"), (-1.0, 0.0, VK_GAMEPAD_X, "X"), (0.0, -1.0, VK_GAMEPAD_Y, "Y")];
        for (i, (x, y, key, name)) in buttons.into_iter().enumerate() {
            let t = lit(key);
            let b = boxed(308.0 + x * 28.0 - 16.0, 112.0 + y * 28.0 - 16.0, 32.0, 32.0);
            c.fill(b, 16.0 * u, blend(off, ink, t));
            let mark = blend(rgb(0xf1f2f6), on(ink), t);
            if style == 0 {
                c.text(b, name, font(17.0 * u).bold(), Side::Center, mark);
                continue;
            }
            let (m, w) = (b.middle(13.0 * u, 13.0 * u), 2.4 * u);
            match i {
                0 => {
                    c.line(m.x, m.y, m.end(), m.foot(), w, mark);
                    c.line(m.end(), m.y, m.x, m.foot(), w, mark);
                }
                1 => c.frame(m.pad(-0.8 * u, -0.8 * u), 9.0 * u, w, mark),
                2 => c.frame(m, 1.0 * u, w, mark),
                _ => {
                    let (top, low) = (m.y - 1.0 * u, m.foot() - 1.5 * u);
                    let points = [(m.x + m.w / 2.0, top), (m.end() + 1.0 * u, low), (m.x - 1.0 * u, low)];
                    let straight = [1, 2, 0].map(|i| [points[(i + 2) % 3], points[i], points[i]]);
                    c.shape(points[0], &straight, fade(mark, 0.0), w, mark);
                }
            }
        }
    }

    fn mouse(&mut self, r: Rect, u: f32, ink: Color) {
        let [l, m, right, back, next] = [0x01, 0x04, 0x02, 0x05, 0x06].map(|c| self.lit(c));
        let c = &self.canvas;
        let (dark, white) = (fade(rgb(0x14151b), 0.72), rgb(0xffffff));
        c.fill(r, 72.0 * u, dark);
        c.round_clip(r, 72.0 * u);
        let mut top = Rect { h: 96.0 * u, ..r };
        c.fill(top.left(74.0 * u), 0.0, fade(ink, l));
        c.fill(top.right(74.0 * u), 0.0, fade(ink, right));
        c.unround();
        let line = fade(white, 0.28);
        c.line(r.x, r.y + 97.0 * u, r.end(), r.y + 97.0 * u, 2.0 * u, line);
        c.line(r.x + 75.0 * u, r.y, r.x + 75.0 * u, r.y + 97.0 * u, 2.0 * u, line);
        c.frame(r, 72.0 * u, 2.5 * u, line);
        let wheel = Rect::new(r.x + 64.0 * u, r.y + 30.0 * u, 22.0 * u, 44.0 * u);
        c.fill(wheel, 11.0 * u, blend(rgb(0x3a3d49), ink, m));
        c.frame(wheel, 11.0 * u, 2.0 * u, line);
        for (i, t) in [next, back].into_iter().enumerate() {
            let side = Rect::new(r.x - 5.0 * u, r.y + (108.0 + 42.0 * i as f32) * u, 13.0 * u, 36.0 * u);
            c.fill(side, 6.0 * u, blend(rgb(0x3a3d49), ink, t));
        }
    }

    /// The keys pressed last, the newest at the end.
    fn chips(&mut self, r: Rect, u: f32, lit: Color) {
        let now = self.now;
        for code in keys(LATEST) {
            let (is, old) = (self.down(code), self.latest.iter().rposition(|k| k.0 == code && k.2));
            match old {
                Some(i) if is => self.latest[i].1 = now,
                Some(i) => self.latest[i].2 = false,
                None if is && name(code).is_some() => self.latest.push_back((code, now, true)),
                None => {}
            }
        }
        self.latest.retain(|k| now - k.1 < 1.6);
        let mut row = r;
        for (code, since, held) in self.latest.iter().rev() {
            let text = name(*code).unwrap_or_default();
            let w = (self.canvas.width(&text, font(24.0 * u).bold()) + 34.0 * u).max(62.0 * u);
            if row.w < w {
                break;
            }
            let at = row.right(w);
            row.right(GAP * u);
            let c = &self.canvas;
            let a = ((1.6 - (now - since)) * 2.5).clamp(0.0, 1.0);
            let (back, ink) = if *held { (lit, on(lit)) } else { (fade(rgb(0x14151b), 0.78), rgb(0xf1f2f6)) };
            c.fill(at.pad(0.0, 4.0 * u), 12.0 * u, fade(back, a));
            c.text(at, &text, font(24.0 * u).bold(), Side::Center, fade(ink, a));
        }
    }

    // ---- The figure ----

    fn over(&self, texture: &ID3D11Texture2D) -> Result<ID2D1Bitmap1> {
        over(&self.context, texture, D2D1_ALPHA_MODE_PREMULTIPLIED)
    }

    /// What a figure does now: it follows the voice, the mouse and the keys.
    fn act(&mut self, l: &Layer) -> Act {
        let time = self.now;
        let ([loud, x, y], typing) = match &self.tape {
            Some((tape, t)) => (tape.point(*t), tape.down(tape::ANY, *t)),
            None => {
                let [x, y] = tape::mouse();
                ([audio::voice().unwrap_or(0.0), x, y], typing())
            }
        };
        // Speech is around -20 dB, which should open the mouth well.
        let open = ((20.0 * loud.max(1e-5).log10() + 46.0) / 34.0).clamp(0.0, 1.0);
        self.voice = self.ease(self.voice, open, if open > self.voice { 40.0 } else { 14.0 });
        self.look = [0, 1].map(|i| self.ease(self.look[i], [x, y][i], 7.0));
        // The hand on this side of the picture takes the keyboard, the other one the mouse.
        let clicking = CLICKS.into_iter().any(|c| self.down(c));
        self.left = self.ease(self.left, typing as u8 as f32, 26.0);
        self.right = self.ease(self.right, clicking as u8 as f32, 26.0);
        Act {
            time,
            mouth: self.voice,
            blink: 1.0 - ((time % 3.7 - 0.09).abs() / 0.09).min(1.0),
            look: self.look,
            left: self.left,
            right: self.right,
            turned: (l.speed - 0.5) * std::f32::consts::TAU,
            motion: l.motion,
            view: l.style.saturating_sub(OWN),
        }
    }

    fn figure(&mut self, r: Rect, l: &Layer) {
        let act = self.act(l);
        if l.style >= OWN {
            return self.model(r, l, &act);
        }
        if self.figure.is_none() {
            let Ok(f) = Figure::new(&self.device) else { return };
            let Ok(b) = self.over(&f.texture) else { return };
            self.figure = Some((f, b));
        }
        let c = rgb(colour(l.ink, &INKS));
        let pose = Pose {
            time: act.time,
            mouth: act.mouth,
            look: act.look,
            who: l.style as f32,
            blink: act.blink,
            left: act.left,
            right: act.right,
            fur: [c.r, c.g, c.b, 1.0],
        };
        let Some((f, bitmap)) = &self.figure else { return };
        // Drawing waits until the end, but the next figure uses the same picture again.
        let _ = unsafe { self.context.Flush(None, None) };
        f.draw(&pose);
        if let Ok(b) = bitmap.cast::<ID2D1Bitmap>() {
            self.canvas.stretch(r, &b, 1.0);
        }
    }

    /// A figure from a file. Until it is read, and if it cannot be, there is only a sign while arranging.
    fn model(&mut self, r: Rect, l: &Layer, act: &Act) {
        let slot = match self.models.get(&l.text) {
            Some(m) => m.0.clone(),
            None if l.text.is_empty() => Arc::default(),
            None => self.models.entry(l.text.clone()).or_insert_with(|| (model::open(&l.text), None)).0.clone(),
        };
        let made = if self.patient && !l.text.is_empty() { Some(slot.wait()) } else { slot.get() };
        let Some(Ok(m)) = made else {
            if self.arranging {
                self.empty(r, '\u{e77b}');
            }
            return;
        };
        if self.models.get(&l.text).is_some_and(|e| e.1.is_none()) {
            let made = Body::new(&self.device, m).and_then(|b| self.over(&b.texture).map(|o| (b, o)));
            let made = made.inspect_err(|e| crate::log(&format!("{}: {e}", l.text))).ok();
            self.models.entry(l.text.clone()).and_modify(|e| e.1 = Some(made));
        }
        let Some((_, Some(Some((body, bitmap))))) = self.models.get(&l.text) else { return };
        let _ = unsafe { self.context.Flush(None, None) };
        body.draw(m, act);
        if let Ok(b) = bitmap.cast::<ID2D1Bitmap>() {
            self.canvas.stretch(r, &b, 1.0);
        }
    }

    // ---- The song ----

    /// One line that moves back and forth if it is too long.
    fn ticker(&self, r: Rect, text: &str, f: Font, ink: Color, side: Side) {
        let (c, side) = (&self.canvas, if side == Side::Left && is_arabic(text) { Side::Right } else { side });
        let w = c.width(text, f);
        if w <= r.w {
            return c.text(r, text, f, side, ink);
        }
        let more = w - r.w;
        // It rests at both ends.
        let way = more / (f.size * 1.6);
        let t = self.now % (way * 2.0 + 5.0);
        let part = ((t - 2.5).clamp(0.0, way) - (t - way - 5.0).clamp(0.0, way)) / way;
        let part = if is_arabic(text) { 1.0 - part } else { part };
        c.clip(r);
        c.text(Rect { x: r.x - more * part, w: w + 2.0, ..r }, text, f, Side::Left, ink);
        c.unclip();
    }

    /// The cover, or a note where there is none.
    fn sleeve(&self, r: Rect, radius: f32) {
        match &self.cover {
            Some((_, b)) => self.canvas.image(r, radius, b),
            None => {
                self.canvas.fill(r, radius, fade(rgb(0xffffff), 0.12));
                self.canvas.icon(r, '\u{ec4f}', r.h * 0.42, fade(rgb(0xffffff), 0.8));
            }
        }
    }

    /// Bars that dance while it plays.
    fn bars(&self, r: Rect, playing: bool) {
        let (time, w) = (self.now, r.w / 7.0);
        for i in 0..4 {
            let k = i as f32;
            let wave = (time * (5.1 + k * 1.3) + k * 1.9).sin() * 0.5 + (time * (3.3 + k * 0.7) + k).sin() * 0.5;
            let h = r.h * if playing { 0.55 + 0.42 * wave } else { 0.18 };
            self.canvas.fill(Rect::new(r.x + k * w * 2.0, r.foot() - h, w, h), w / 2.0, rgb(0x1ed760));
        }
    }

    fn song(&mut self, r: Rect, style: u32) {
        let song = match &self.tape {
            Some((tape, t)) => tape.song(*t),
            None => self.music.get_or_insert_with(music::open).song.lock().unwrap().clone(),
        };
        let song = song.filter(|s| s.playing || self.arranging);
        if song.is_none() && !self.arranging {
            return;
        }
        let words = |t: &str| crate::lang::tr(t).to_string();
        let song = song.unwrap_or_else(|| Song::none(words("اسم الأغنية"), words("شغّل أغنية في Spotify")));
        match &song.cover {
            Some(p) if self.cover.as_ref().is_none_or(|c| !Arc::ptr_eq(&c.0, p)) => {
                self.cover = self.canvas.bitmap(p.0, p.1, &p.2).ok().map(|b| (p.clone(), b));
            }
            None => self.cover = None,
            _ => {}
        }
        let c = &self.canvas;
        let [red, green, blue] = song.tint;
        let tint = Color { r: red, g: green, b: blue, a: 1.0 };
        let (white, soft) = (rgb(0xffffff), fade(rgb(0xffffff), 0.72));
        let u = r.h / [132.0, 64.0, 392.0][style.min(COVER) as usize];
        let radius = 20.0 * u;
        c.shade(r, radius, blend(tint, rgb(0x0d0e12), 0.45), blend(tint, rgb(0x0d0e12), 0.78));
        c.frame(r, radius, 1.2 * u, fade(white, 0.14));
        let line = |r: Rect| {
            c.fill(r, r.h, fade(white, 0.22));
            let part = if song.length > 0.0 { (song.at() / song.length) as f32 } else { 0.0 };
            c.fill(Rect { w: (r.w * part).max(r.h), ..r }, r.h, white);
        };
        let clock = |s: f64| crate::ui::pages::clock(s as i64);
        let small = font(12.5 * u).bold();
        match style {
            STRIP => {
                let mut row = r.pad(9.0 * u, 9.0 * u);
                self.sleeve(row.left(46.0 * u), 12.0 * u);
                row.left(12.0 * u);
                self.bars(row.right(24.0 * u).middle(24.0 * u, 20.0 * u), song.playing);
                row.right(14.0 * u);
                self.ticker(row.top(25.0 * u), &song.title, font(16.5 * u).heavy(), white, Side::Left);
                self.ticker(row, &song.artist, font(13.0 * u), soft, Side::Left);
            }
            COVER => {
                let mut c = r.pad(16.0 * u, 16.0 * u);
                self.sleeve(c.top(268.0 * u), 14.0 * u);
                c.top(10.0 * u);
                self.ticker(c.top(32.0 * u), &song.title, font(21.0 * u).heavy(), white, Side::Center);
                self.ticker(c.top(22.0 * u), &song.artist, font(15.0 * u), soft, Side::Center);
                line(c.top(18.0 * u).middle(c.w, 4.0 * u));
            }
            _ => {
                let mut row = r.pad(14.0 * u, 14.0 * u);
                self.sleeve(row.left(104.0 * u), 12.0 * u);
                row.left(16.0 * u);
                row.right(4.0 * u);
                row.top(4.0 * u);
                let mut head = row.top(32.0 * u);
                self.bars(head.right(26.0 * u).middle(26.0 * u, 20.0 * u), song.playing);
                head.right(12.0 * u);
                self.ticker(head, &song.title, font(21.0 * u).heavy(), white, Side::Left);
                self.ticker(row.top(24.0 * u), &song.artist, font(15.0 * u), soft, Side::Left);
                row.top(10.0 * u);
                line(row.top(5.0 * u));
                row.top(3.0 * u);
                let times = row.top(20.0 * u);
                c.text(times, &clock(song.at()), small, Side::Left, soft);
                c.text(times, &clock(song.length), small, Side::Right, soft);
            }
        }
    }
}

/// How long to wait before looking for a window again.
const TRY: std::time::Duration = std::time::Duration::from_secs(1);

/// A picture on the graphics card, for Direct2D to draw.
fn over(context: &ID2D1DeviceContext, texture: &ID3D11Texture2D, alpha: D2D1_ALPHA_MODE) -> Result<ID2D1Bitmap1> {
    let how = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: alpha },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    unsafe { context.CreateBitmapFromDxgiSurface(&texture.cast::<IDXGISurface>()?, Some(&how)) }
}

/// The box of a layer that is not a text.
fn place(area: Rect, l: &Layer, ratio: f32) -> Rect {
    let w = l.size * area.w;
    Rect::new(area.x + l.x * area.w, area.y + l.y * area.h, 0.0, 0.0).middle(w, w / ratio)
}

/// A picture from a capture, with everything laid over it.
pub struct Stage {
    context: ID3D11DeviceContext,
    draw: ID2D1DeviceContext,
    pub texture: ID3D11Texture2D,
    size: (f32, f32),
    pub painter: Painter,
}

impl Stage {
    /// `alpha` says whether it can be seen through.
    pub fn new(device: &ID3D11Device, (w, h): (u32, u32), alpha: D2D1_ALPHA_MODE) -> Result<Stage> {
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            };
            let mut texture = None;
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.unwrap();
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)?;
            let draw = factory
                .CreateDevice(&device.cast::<windows::Win32::Graphics::Dxgi::IDXGIDevice>()?)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let how = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: alpha },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            draw.SetTarget(&draw.CreateBitmapFromDxgiSurface(&texture.cast::<IDXGISurface>()?, Some(&how))?);
            draw.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let painter = Painter::new(device, &draw)?;
            Ok(Stage { context: device.GetImmediateContext()?, draw, texture, size: (w as f32, h as f32), painter })
        }
    }

    /// Puts covers and layers over a copy of `from`, which stays as it is.
    pub fn compose(&mut self, from: &ID3D11Texture2D, covers: &[Rect], layers: &[&Layer]) -> Result<()> {
        unsafe {
            self.context.CopyResource(&self.texture, from);
            self.draw.BeginDraw();
            let area = Rect::new(0.0, 0.0, self.size.0, self.size.1);
            if layers.iter().any(|l| l.kind == Kind::Blur) {
                self.painter.blur(area, layers, &over(&self.draw, from, D2D1_ALPHA_MODE_IGNORE)?.cast()?);
            }
            // After that, so that nothing of a hidden program shows through.
            covers.iter().for_each(|r| self.painter.cover(*r));
            self.painter.draw(area, layers);
            self.draw.EndDraw(None, None)
        }
    }
}

/// The layers of a finished clip on one picture that can be seen through, each in a place of its own,
/// for ffmpeg to cut out and lay over the video. Much smaller than a picture of the whole video.
pub struct Sheet {
    stage: Stage,
    copy: ID3D11Texture2D,
    area: Rect,
    layers: Vec<(Layer, Place)>,
    pub size: (u32, u32),
}

/// Where a layer is on the sheet, its size, and where it belongs on the video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub sheet: (u32, u32),
    pub size: (u32, u32),
    pub video: (u32, u32),
}

/// Puts boxes into rows, and says how large everything is then.
fn rows(boxes: &[(u32, u32)]) -> (Vec<(u32, u32)>, (u32, u32)) {
    let (mut x, mut y, mut tall, mut size) = (0, 0, 0, (2, 2));
    let mut places = vec![];
    for (w, h) in boxes {
        if x > 0 && x + w > 8192 {
            (x, y, tall) = (0, y + tall, 0);
        }
        places.push((x, y));
        (x, tall) = (x + w, tall.max(*h));
        size = (size.0.max(x), size.1.max(y + h));
    }
    (places, size)
}

impl Sheet {
    /// `video` is the size of the video. The places are those of the layers in the same order; one
    /// that is outside of the video has none.
    pub fn new(layers: &[Layer], tape: &Arc<Tape>, video: (u32, u32)) -> Result<(Sheet, Vec<Option<Place>>)> {
        let mut device = None;
        for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
            let made =
                unsafe { D3D11CreateDevice(None, kind, Default::default(), flags, None, D3D11_SDK_VERSION, Some(&mut device), None, None) };
            if made.is_ok() {
                break;
            }
        }
        let device = device.ok_or(Error::from(windows::Win32::Foundation::E_FAIL))?;
        let area = Rect::new(0.0, 0.0, video.0 as f32, video.1 as f32);
        let ready = |size, t| -> Result<Stage> {
            let mut stage = Stage::new(&device, size, D2D1_ALPHA_MODE_PREMULTIPLIED)?;
            (stage.painter.patient, stage.painter.tape) = (true, Some((tape.clone(), t)));
            Ok(stage)
        };
        // Only drawing tells how large they are.
        let mut first = ready((16, 16), 0.0)?;
        unsafe { first.draw.BeginDraw() };
        let boxes = first.painter.draw(area, &layers.iter().collect::<Vec<_>>());
        unsafe { first.draw.EndDraw(None, None)? };
        let cells: Vec<Option<[u32; 4]>> = layers
            .iter()
            .zip(boxes)
            .map(|(l, r)| {
                let r = turned(r, l.turn);
                // Outlines and lines reach out a little.
                let more = 4.0 + r.w.min(r.h) * 0.03;
                let r = r.pad(-more, -more).both(area);
                let even = |v: f32| v as u32 / 2 * 2;
                let (x, y) = (even(r.x), even(r.y));
                let size = |from: u32, to: f32, all: u32| (even(to + 1.99).min(all / 2 * 2)).saturating_sub(from);
                let (w, h) = (size(x, r.end(), video.0), size(y, r.foot(), video.1));
                (r.w > 0.0 && r.h > 0.0 && w > 0 && h > 0).then_some([x, y, w, h])
            })
            .collect();
        let (at, size) = rows(&cells.iter().flatten().map(|c| (c[2], c[3])).collect::<Vec<_>>());
        let mut at = at.into_iter();
        let places: Vec<Option<Place>> =
            cells.iter().map(|c| c.and_then(|c| Some(Place { sheet: at.next()?, size: (c[2], c[3]), video: (c[0], c[1]) }))).collect();
        let stage = ready(size, 0.0)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { stage.texture.GetDesc(&mut desc) };
        (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
        let mut copy = None;
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut copy))? };
        let copy = copy.ok_or(Error::from(windows::Win32::Foundation::E_FAIL))?;
        let layers = layers.iter().zip(&places).filter_map(|(l, p)| Some((l.clone(), (*p)?))).collect();
        Ok((Sheet { stage, copy, area, layers, size }, places))
    }

    /// The sheet at this second of the clip: BGRA, colours already multiplied by alpha.
    pub fn draw(&mut self, t: f64) -> Result<Vec<u8>> {
        let (s, c) = (&mut self.stage, &self.copy);
        if let Some(tape) = &mut s.painter.tape {
            tape.1 = t;
        }
        unsafe {
            s.draw.BeginDraw();
            s.draw.Clear(None);
            s.painter.begin(&self.layers.iter().map(|l| &l.0).collect::<Vec<_>>());
            for (l, p) in &self.layers {
                let cell = Rect::new(p.sheet.0 as f32, p.sheet.1 as f32, p.size.0 as f32, p.size.1 as f32);
                s.painter.canvas.clip(cell);
                let (x, y) = (cell.x - p.video.0 as f32, cell.y - p.video.1 as f32);
                s.draw.SetTransform(&Matrix3x2 { M31: x, M32: y, ..Matrix3x2::identity() });
                s.painter.layer(self.area, l);
                s.draw.SetTransform(&Matrix3x2::identity());
                s.painter.canvas.unclip();
            }
            s.draw.EndDraw(None, None)?;
            s.context.CopyResource(c, &s.texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            s.context.Map(c, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let line = self.size.0 as usize * 4;
            let mut out = Vec::with_capacity(line * self.size.1 as usize);
            for y in 0..self.size.1 as usize {
                out.extend_from_slice(std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), line));
            }
            s.context.Unmap(c, 0);
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HMODULE;

    #[test]
    fn a_sheet_has_a_place_for_every_layer() {
        let _ = wasapi::initialize_mta().ok();
        assert_eq!(rows(&[(8000, 10), (100, 30), (200, 20), (300, 4)]), (vec![(0, 0), (8000, 0), (0, 30), (200, 30)], (8100, 50)));
        let shape = Layer { size: 0.1, ratio: Some(1.0), ink: 3, ..Layer::new(1, Kind::Shape, "") };
        let half = Layer { x: 0.0, alpha: 0.5, ..shape.clone() };
        let turned = Layer { x: 0.8, turn: 45.0, ..shape.clone() };
        let (mut sheet, places) = Sheet::new(&[shape, half, turned], &Arc::default(), (640, 360)).unwrap();
        let pixels = sheet.draw(0.0).unwrap();
        let places: Vec<Place> = places.into_iter().map(Option::unwrap).collect();
        // One reaches out of the video, and only the part inside counts.
        assert!(places[1].video.0 == 0 && places[1].size.0 < places[0].size.0 && places[2].size.0 > places[0].size.0);
        let at = |x: f32, y: f32, p: &Place| {
            let (x, y) = (x as u32 - p.video.0 + p.sheet.0, y as u32 - p.video.1 + p.sheet.1);
            pixels[(y * sheet.size.0 + x) as usize * 4 + 3]
        };
        assert_eq!(at(320.0, 180.0, &places[0]), 255);
        assert!((120..136).contains(&at(5.0, 180.0, &places[1])));
        // Turned, its corner is above its middle, and nothing is where the corner was.
        assert_eq!((at(512.0, 180.0 - 40.0, &places[2]), at(512.0 - 29.0, 180.0 - 29.0, &places[2])), (255, 0));
    }

    /// Both looks of a controller next to each other, with buttons held. RECORDER_PAD keeps the picture.
    #[test]
    fn a_controller_shows_what_is_held() {
        let held = [VK_GAMEPAD_A, VK_GAMEPAD_Y, VK_GAMEPAD_LEFT_SHOULDER, VK_GAMEPAD_DPAD_LEFT, VK_GAMEPAD_RIGHT_THUMBSTICK_BUTTON];
        let tape = Tape::still(&held.map(|k| k.0), [0.7, 0.7, 0.0, 0.0, 1.0, 0.3]);
        let one = |x: f32, style, ink| Layer { x, style, ink, y: 0.5, size: 0.5, ..Layer::new(1, Kind::Pad, "") };
        let layers = [one(0.25, 0, 0), one(0.75, 1, crate::studio::ink(0xff2080, &INKS))];
        let (mut sheet, places) = Sheet::new(&layers, &Arc::new(tape), (1600, 568)).unwrap();
        let pixels = sheet.draw(0.0).unwrap();
        if let Ok(file) = std::env::var("RECORDER_PAD") {
            std::fs::write(format!("{file}-{}x{}.bgra", sheet.size.0, sheet.size.1), &pixels).unwrap();
        }
        // A place on the drawing, which is twice as large as its own measure.
        let at = |i: usize, x: u32, y: u32| {
            let p = places[i].as_ref().unwrap();
            let (x, y) = (i as u32 * 800 + x * 2 - p.video.0 + p.sheet.0, y * 2 - p.video.1 + p.sheet.1);
            let k = (y * sheet.size.0 + x) as usize * 4;
            [pixels[k + 2], pixels[k + 1], pixels[k]]
        };
        // The lowest of the four buttons, beside its sign, and the right one.
        assert_eq!([at(0, 308, 153), at(1, 308, 153)], [[255; 3], [255, 32, 128]]);
        assert!(at(0, 336, 125)[0] < 100);
    }

    /// Lays everything over a plain picture and looks at the result. With RECORDER_SHOT set to a
    /// file, that picture (BGRA, 1280x720) is kept.
    #[test]
    fn layers_appear_where_they_belong() {
        unsafe {
            let (mut d, mut c, mut plain) = (None, None, None);
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d),
                None,
                Some(&mut c),
            )
            .unwrap();
            let (d, c) = (d.unwrap(), c.unwrap());
            let mut stage = Stage::new(&d, (1280, 720), D2D1_ALPHA_MODE_IGNORE).unwrap();
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            stage.texture.GetDesc(&mut desc);
            let grey = vec![0x50u8; 1280 * 720 * 4];
            let data = D3D11_SUBRESOURCE_DATA { pSysMem: grey.as_ptr() as _, SysMemPitch: 1280 * 4, SysMemSlicePitch: 0 };
            d.CreateTexture2D(&desc, Some(&data), Some(&mut plain)).unwrap();
            let mut layers: Vec<Layer> = (0..4)
                .map(|i| {
                    let mut l = Layer::new(1, Kind::Figure, "");
                    (l.style, l.x, l.y, l.ink) = (i as u32, 0.14 + 0.24 * i as f32, 0.3, [5, 0, 6, 4][i]);
                    l
                })
                .collect();
            layers.push(Layer { y: 0.8, ink: 2, style: BOXED, ..Layer::new(1, Kind::Text, "نص Text") });
            let covers = [Rect::new(10.0, 500.0, 200.0, 150.0)];
            stage.compose(&plain.unwrap(), &covers, &layers.iter().collect::<Vec<_>>()).unwrap();
            (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let (mut copy, mut map) = (None, D3D11_MAPPED_SUBRESOURCE::default());
            d.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
            let copy = copy.unwrap();
            c.CopyResource(&copy, &stage.texture);
            c.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let mut pixels = Vec::new();
            for y in 0..720 {
                pixels.extend_from_slice(std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), 1280 * 4));
            }
            if let Ok(file) = std::env::var("RECORDER_SHOT") {
                std::fs::write(file, &pixels).unwrap();
            }
            let at = |x: usize, y: usize| <[u8; 3]>::try_from(&pixels[(y * 1280 + x) * 4..][..3]).unwrap();
            assert_eq!((at(640, 460), at(20, 510)), ([0x50; 3], [0x1c, 0x17, 0x16]));
            // Every figure stands in its place, and the text on its box.
            assert!((0..4).all(|i| at((1280.0 * (0.14 + 0.24 * i as f32)) as usize, 216) != [0x50; 3]));
            assert_ne!(at(640, 576), [0x50; 3]);
        }
    }
}
