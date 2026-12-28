//! Draws the layers, on a recorded picture as well as on the page where they are arranged.
use crate::record::audio;
use crate::studio::figure::{Figure, Pose};
use crate::studio::{INKS, Kind, Layer, PULSE, TO_LEFT, TO_RIGHT, TYPED, camera};
use crate::ui::gfx::*;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;
use windows::Win32::Foundation::{GENERIC_READ, POINT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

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

fn down(code: u16) -> bool {
    // Asking for the state now needs no hook, which would slow every key press of a game down.
    unsafe { GetAsyncKeyState(code as i32) as u16 & 0x8000 != 0 }
}

/// Width by height that a layer keeps, whatever its size.
fn shape(l: &Layer) -> f32 {
    match (l.kind, l.style) {
        (Kind::Camera, WIDE) => 16.0 / 9.0,
        (Kind::Keys, BOARD_AND_MOUSE) => 590.0 / 304.0,
        (Kind::Keys, BOARD) => 400.0 / 304.0,
        (Kind::Keys, MOUSE) => 150.0 / 230.0,
        (Kind::Keys, _) => 590.0 / 70.0,
        _ => 1.0,
    }
}

pub struct Painter {
    device: ID3D11Device,
    context: ID2D1DeviceContext,
    canvas: Canvas,
    begin: Instant,
    drawn: Instant,
    step: f32,
    figure: Option<(Figure, ID2D1Bitmap1)>,
    images: HashMap<String, Option<ID2D1Bitmap>>,
    cameras: HashMap<String, (Arc<camera::Feed>, u64, Option<ID2D1Bitmap>)>,
    /// How much each key glows.
    glow: HashMap<u16, f32>,
    /// Keys pressed lately, and whether each one is still down.
    latest: VecDeque<(u16, Instant, bool)>,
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
            drawn: now,
            step: 0.0,
            figure: None,
            images: HashMap::new(),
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
        self.step = self.drawn.elapsed().as_secs_f32().min(0.2);
        self.drawn = Instant::now();
        self.cameras.retain(|name, _| layers.iter().any(|l| l.kind == Kind::Camera && l.text == *name));
        layers.iter().map(|l| self.layer(area, l)).collect()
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

    fn layer(&mut self, area: Rect, l: &Layer) -> Rect {
        if l.kind == Kind::Text {
            return self.text(area, l);
        }
        let mut ratio = shape(l);
        let image = if l.kind == Kind::Image { self.image(&l.text) } else { None };
        if let Some(b) = &image {
            let s = unsafe { b.GetSize() };
            ratio = s.width / s.height.max(1.0);
        }
        let w = l.size * area.w;
        let at = Rect::new(area.x + l.x * area.w, area.y + l.y * area.h, 0.0, 0.0);
        let r = at.middle(w, w / ratio);
        match l.kind {
            Kind::Image => match image {
                Some(b) => self.canvas.stretch(r, &b, 1.0),
                None => self.empty(r, '\u{eb9f}'),
            },
            Kind::Camera => self.camera(r, l),
            Kind::Keys => self.keys(r, l.style),
            Kind::Figure => self.figure(r, l),
            Kind::Text => {}
        }
        r
    }

    fn empty(&self, r: Rect, icon: char) {
        self.canvas.fill(r, r.h * 0.1, fade(rgb(0x1c1e26), 0.85));
        self.canvas.icon(r, icon, r.h * 0.3, rgb(0x8a8f9e));
    }

    // ---- Text ----

    fn text(&mut self, area: Rect, l: &Layer) -> Rect {
        let time = self.begin.elapsed().as_secs_f32();
        let c = &self.canvas;
        let px = l.size * area.h;
        let f = font(px).heavy();
        let (w, h) = c.measure(&l.text, f, 1e5);
        let at = Rect::new(area.x + l.x * area.w, area.y + l.y * area.h, 0.0, 0.0);
        let mut all = at.middle(w + px * 0.8, h + px * 0.25);
        let (words, mut ink) = (at.middle(w + 2.0, h), rgb(INKS[l.ink as usize % INKS.len()]));
        let dark = INKS[l.ink as usize % INKS.len()] == 0x23262e;
        let other = rgb(if dark { 0xffffff } else { 0x0c0d11 });
        let runs = l.motion == TO_LEFT || l.motion == TO_RIGHT;
        if runs {
            all = Rect { x: area.x, w: area.w, ..all };
        }
        let back = if l.style == BOXED { 0.78 } else { 0.0 };
        if back > 0.0 {
            c.fill(all, if runs { 0.0 } else { px * 0.28 }, fade(other, back));
        }
        if l.motion == PULSE {
            ink = fade(ink, 0.62 + 0.38 * (time * (1.0 + 6.0 * l.speed)).sin());
        }
        let mut text = l.text.clone();
        if l.motion == TYPED {
            // Letter by letter, a rest, and again.
            let letters = text.chars().count();
            let n = (time * (3.0 + 27.0 * l.speed)) as usize % (letters + (4.0 * (3.0 + 27.0 * l.speed)) as usize);
            text = text.chars().take(n).collect();
        }
        let Ok(made) = c.layout(&text, f, if is_arabic(&l.text) { Side::Right } else { Side::Left }, words.w, words.h) else { return all };
        let say = |x: f32| {
            if l.style == OUTLINED {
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
        all
    }

    // ---- Pictures ----

    fn image(&mut self, path: &str) -> Option<ID2D1Bitmap> {
        if let Some(b) = self.images.get(path) {
            return b.clone();
        }
        let load = || -> Result<ID2D1Bitmap> {
            unsafe {
                let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
                let from = wic.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
                let frame = from.GetFrame(0)?;
                let (mut w, mut h) = (0, 0);
                frame.GetSize(&mut w, &mut h)?;
                // Never larger than a screen could show.
                let less = (2048.0 / w.max(h).max(1) as f32).min(1.0);
                let small = wic.CreateBitmapScaler()?;
                let (w, h) = (((w as f32 * less) as u32).max(1), ((h as f32 * less) as u32).max(1));
                small.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
                let to = wic.CreateFormatConverter()?;
                to.Initialize(&small, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
                let mut pixels = vec![0u8; (w * h * 4) as usize];
                to.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
                self.canvas.bitmap(w, h, &pixels)
            }
        };
        let made = if path.is_empty() { None } else { load().inspect_err(|e| crate::log(&format!("{path}: {e}"))).ok() };
        self.images.insert(path.into(), made.clone());
        made
    }

    fn camera(&mut self, r: Rect, l: &Layer) {
        let (feed, seen, bitmap) = self.cameras.entry(l.text.clone()).or_insert_with(|| (camera::open(&l.text), 0, None));
        {
            let p = feed.picture.lock().unwrap();
            if p.count == 0 {
                *bitmap = None;
            } else if *seen != p.count {
                let size = bitmap.as_ref().map(|b| unsafe { b.GetPixelSize() });
                if size.is_none_or(|s| (s.width, s.height) != (p.w, p.h)) {
                    let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE };
                    let how = D2D1_BITMAP_PROPERTIES { pixelFormat: format, dpiX: 96.0, dpiY: 96.0 };
                    *bitmap = unsafe { self.canvas.rt.CreateBitmap(D2D_SIZE_U { width: p.w, height: p.h }, None, 0, &how) }.ok();
                }
                if let Some(b) = bitmap {
                    let _ = unsafe { b.CopyFromMemory(None, p.pixels.as_ptr() as _, p.w * 4) };
                }
            }
            *seen = p.count;
        }
        let radius = if l.style == ROUND { r.w / 2.0 } else { r.h * 0.09 };
        let Some(b) = bitmap.clone() else {
            self.canvas.fill(r, radius, fade(rgb(0x1c1e26), 0.92));
            return self.canvas.icon(r, '\u{e722}', r.h * 0.28, rgb(0x8a8f9e));
        };
        if l.mirror {
            let middle = r.x + r.w / 2.0;
            let mut turned = windows_numerics::Matrix3x2::identity();
            (turned.M11, turned.M31) = (-1.0, middle * 2.0);
            let mut before = windows_numerics::Matrix3x2::identity();
            unsafe {
                self.canvas.rt.GetTransform(&mut before);
                self.canvas.rt.SetTransform(&turned);
                self.canvas.image(r, radius, &b);
                self.canvas.rt.SetTransform(&before);
            }
        } else {
            self.canvas.image(r, radius, &b);
        }
        self.canvas.frame(r, radius, (r.w * 0.012).max(1.0), fade(rgb(INKS[l.ink as usize % INKS.len()]), 0.95));
    }

    // ---- Keys ----

    fn lit(&mut self, code: u16) -> f32 {
        let is = down(code) as u8 as f32;
        let now = self.glow.get(&code).copied().unwrap_or(0.0);
        // At once when it is pressed, and softly when it is let go.
        let next = if is > now { 1.0 } else { self.ease(now, is, 14.0) };
        self.glow.insert(code, next);
        next
    }

    fn key(&self, r: Rect, u: f32, text: &str, t: f32) {
        let c = &self.canvas;
        let r = Rect { y: r.y + t * 2.5 * u, ..r };
        c.fill(r, 11.0 * u, blend(fade(rgb(0x14151b), 0.72), rgb(0xffffff), t));
        c.frame(r, 11.0 * u, 2.0 * u, fade(rgb(0xffffff), 0.22 + 0.5 * t));
        let size = if text.chars().count() > 1 { 17.0 } else { 24.0 };
        c.text(r, text, font(size * u).bold(), Side::Center, blend(rgb(0xf1f2f6), rgb(0x14151b), t));
    }

    fn keys(&mut self, r: Rect, style: u32) {
        let u = r.h / [304.0, 304.0, 230.0, 70.0][style.min(3) as usize];
        if style == LATEST {
            return self.chips(r, u);
        }
        if style != MOUSE {
            for (i, row) in ROWS.iter().enumerate() {
                let mut x = r.x;
                for (name, code, w) in *row {
                    let t = self.lit(*code);
                    self.key(Rect::new(x, r.y + i as f32 * (KEY + GAP) * u, w * u, KEY * u), u, name, t);
                    x += (w + GAP) * u;
                }
            }
        }
        if style != BOARD {
            self.mouse(Rect::new(r.end() - 150.0 * u, r.y + (r.h - 230.0 * u) / 2.0, 150.0 * u, 230.0 * u), u);
        }
    }

    fn mouse(&mut self, r: Rect, u: f32) {
        let [l, m, right, back, next] = [0x01, 0x04, 0x02, 0x05, 0x06].map(|c| self.lit(c));
        let c = &self.canvas;
        let (dark, white) = (fade(rgb(0x14151b), 0.72), rgb(0xffffff));
        c.fill(r, 72.0 * u, dark);
        c.round_clip(r, 72.0 * u);
        let mut top = Rect { h: 96.0 * u, ..r };
        c.fill(top.left(74.0 * u), 0.0, fade(white, l));
        c.fill(top.right(74.0 * u), 0.0, fade(white, right));
        c.unround();
        let line = fade(white, 0.28);
        c.line(r.x, r.y + 97.0 * u, r.end(), r.y + 97.0 * u, 2.0 * u, line);
        c.line(r.x + 75.0 * u, r.y, r.x + 75.0 * u, r.y + 97.0 * u, 2.0 * u, line);
        c.frame(r, 72.0 * u, 2.5 * u, line);
        let wheel = Rect::new(r.x + 64.0 * u, r.y + 30.0 * u, 22.0 * u, 44.0 * u);
        c.fill(wheel, 11.0 * u, blend(rgb(0x3a3d49), white, m));
        c.frame(wheel, 11.0 * u, 2.0 * u, line);
        for (i, t) in [next, back].into_iter().enumerate() {
            let side = Rect::new(r.x - 5.0 * u, r.y + (108.0 + 42.0 * i as f32) * u, 13.0 * u, 36.0 * u);
            c.fill(side, 6.0 * u, blend(rgb(0x3a3d49), white, t));
        }
    }

    /// The keys pressed last, the newest at the end.
    fn chips(&mut self, r: Rect, u: f32) {
        let now = Instant::now();
        for code in (0x01..=0xdeu16).filter(|c| !matches!(c, 0x03 | 0x10..=0x12)) {
            let (is, old) = (down(code), self.latest.iter().rposition(|k| k.0 == code && k.2));
            match old {
                Some(i) if is => self.latest[i].1 = now,
                Some(i) => self.latest[i].2 = false,
                None if is && name(code).is_some() => self.latest.push_back((code, now, true)),
                None => {}
            }
        }
        self.latest.retain(|k| k.1.elapsed().as_secs_f32() < 1.6);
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
            let a = ((1.6 - since.elapsed().as_secs_f32()) * 2.5).clamp(0.0, 1.0);
            let (back, ink) = if *held { (rgb(0xffffff), rgb(0x14151b)) } else { (fade(rgb(0x14151b), 0.78), rgb(0xf1f2f6)) };
            c.fill(at.pad(0.0, 4.0 * u), 12.0 * u, fade(back, a));
            c.text(at, &text, font(24.0 * u).bold(), Side::Center, fade(ink, a));
        }
    }

    // ---- The figure ----

    fn figure(&mut self, r: Rect, l: &Layer) {
        if self.figure.is_none() {
            let Ok(f) = Figure::new(&self.device) else { return };
            let how = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let made = f.texture.cast::<IDXGISurface>().and_then(|s| unsafe { self.context.CreateBitmapFromDxgiSurface(&s, Some(&how)) });
            let Ok(b) = made else { return };
            self.figure = Some((f, b));
        }
        let time = self.begin.elapsed().as_secs_f32();
        let loud = audio::voice().unwrap_or(0.0);
        // Speech is around -20 dB, which should open the mouth well.
        let open = ((20.0 * loud.max(1e-5).log10() + 46.0) / 34.0).clamp(0.0, 1.0);
        self.voice = self.ease(self.voice, open, if open > self.voice { 40.0 } else { 14.0 });
        let mut p = POINT::default();
        let (w, h) = unsafe {
            let _ = GetCursorPos(&mut p);
            (GetSystemMetrics(SM_CXSCREEN).max(1) as f32, GetSystemMetrics(SM_CYSCREEN).max(1) as f32)
        };
        let to = [p.x as f32 / w * 2.0 - 1.0, 1.0 - p.y as f32 / h * 2.0];
        self.look = [0, 1].map(|i| self.ease(self.look[i], to[i].clamp(-1.0, 1.0), 7.0));
        // The hand on this side of the picture takes the keyboard, the other one the mouse.
        let typing = (0x20..=0x5au16).chain([0x09, 0x0d, 0x08, 0xa0, 0xa2]).any(down);
        let clicking = [0x01, 0x02, 0x04].into_iter().any(down);
        self.left = self.ease(self.left, typing as u8 as f32, 26.0);
        self.right = self.ease(self.right, clicking as u8 as f32, 26.0);
        let blink = 1.0 - ((time % 3.7 - 0.09).abs() / 0.09).min(1.0);
        let c = rgb(INKS[l.ink as usize % INKS.len()]);
        let pose = Pose {
            time,
            mouth: self.voice,
            look: self.look,
            who: l.style as f32,
            blink,
            left: self.left,
            right: self.right,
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
    pub fn new(device: &ID3D11Device, (w, h): (u32, u32)) -> Result<Stage> {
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
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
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
            covers.iter().for_each(|r| self.painter.cover(*r));
            self.painter.draw(Rect::new(0.0, 0.0, self.size.0, self.size.1), layers);
            self.draw.EndDraw(None, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;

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
            let mut stage = Stage::new(&d, (1280, 720)).unwrap();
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
