//! Drawing through Direct2D and DirectWrite, the parts of Windows made for it. Sizes are in
//! 1/96 inch, so everything stays sharp and equally large at any display scaling.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

pub type Color = D2D1_COLOR_F;

pub const fn rgb(c: u32) -> Color {
    Color { r: (c >> 16 & 255) as f32 / 255.0, g: (c >> 8 & 255) as f32 / 255.0, b: (c & 255) as f32 / 255.0, a: 1.0 }
}

pub fn fade(c: Color, a: f32) -> Color {
    Color { a: c.a * a, ..c }
}

pub fn blend(from: Color, to: Color, t: f32) -> Color {
    let part = |a: f32, b: f32| a + (b - a) * t;
    Color { r: part(from.r, to.r), g: part(from.g, to.g), b: part(from.b, to.b), a: part(from.a, to.a) }
}

/// How bright it looks, from 0 to 1. White and black are equally easy to read on 0.18.
pub fn brightness(c: Color) -> f32 {
    let part = |v: f32| ((v + 0.055) / 1.055).powf(2.4);
    0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b)
}

/// White looks better on it than black, in thick letters.
pub fn dark(c: Color) -> bool {
    brightness(c) < 0.3
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Layout is done by cutting pieces off a rectangle. The language runs from the right, so rows
/// are usually cut from there.
impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&mut self, w: f32) -> Rect {
        self.w -= w;
        Rect { x: self.x + self.w, w, ..*self }
    }
    pub fn left(&mut self, w: f32) -> Rect {
        self.x += w;
        self.w -= w;
        Rect { x: self.x - w, w, ..*self }
    }
    pub fn top(&mut self, h: f32) -> Rect {
        self.y += h;
        self.h -= h;
        Rect { y: self.y - h, h, ..*self }
    }
    pub fn bottom(&mut self, h: f32) -> Rect {
        self.h -= h;
        Rect { y: self.y + self.h, h, ..*self }
    }
    pub fn pad(self, x: f32, y: f32) -> Rect {
        Rect { x: self.x + x, y: self.y + y, w: (self.w - x * 2.0).max(0.0), h: (self.h - y * 2.0).max(0.0) }
    }
    /// A box of this size in the middle.
    pub fn middle(self, w: f32, h: f32) -> Rect {
        Rect { x: self.x + (self.w - w) / 2.0, y: self.y + (self.h - h) / 2.0, w, h }
    }
    pub fn has(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn end(self) -> f32 {
        self.x + self.w
    }
    pub fn foot(self) -> f32 {
        self.y + self.h
    }
    pub fn both(self, o: Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rect { x, y, w: (self.end().min(o.end()) - x).max(0.0), h: (self.foot().min(o.foot()) - y).max(0.0) }
    }
    pub fn d2d(self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.end(), bottom: self.foot() }
    }
    fn round(self, r: f32) -> D2D1_ROUNDED_RECT {
        let r = r.min(self.w / 2.0).min(self.h / 2.0).max(0.0);
        D2D1_ROUNDED_RECT { rect: self.d2d(), radiusX: r, radiusY: r }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Right,
    Left,
    Center,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Font {
    pub size: f32,
    pub weight: i32,
    /// Breaks into lines instead of ending with dots.
    pub wrap: bool,
}

pub const fn font(size: f32) -> Font {
    Font { size, weight: 400, wrap: false }
}

impl Font {
    pub const fn bold(self) -> Font {
        Font { weight: 600, ..self }
    }
    pub const fn heavy(self) -> Font {
        Font { weight: 700, ..self }
    }
    pub const fn wrap(self) -> Font {
        Font { wrap: true, ..self }
    }
}

pub fn is_arabic(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb50}'..='\u{fefc}'))
}

/// Anything that can be drawn on: the window, or a picture in memory.
pub struct Canvas {
    pub rt: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    write: IDWriteFactory,
    formats: RefCell<HashMap<(u32, i32, u8), IDWriteTextFormat>>,
    /// The program's own words are drawn here, in the chosen language. Otherwise it is what users wrote.
    pub words: Cell<bool>,
}

fn write_factory() -> Result<IDWriteFactory> {
    unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
}

impl Canvas {
    pub fn new(rt: ID2D1RenderTarget) -> Result<Canvas> {
        unsafe {
            let brush = rt.CreateSolidColorBrush(&rgb(0), None)?;
            Ok(Canvas { rt, brush, write: write_factory()?, formats: RefCell::default(), words: Cell::default() })
        }
    }

    fn paint(&self, c: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&c) };
        &self.brush
    }

    pub fn fill(&self, r: Rect, radius: f32, c: Color) {
        unsafe { self.rt.FillRoundedRectangle(&r.round(radius), self.paint(c)) };
    }

    pub fn frame(&self, r: Rect, radius: f32, width: f32, c: Color) {
        unsafe { self.rt.DrawRoundedRectangle(&r.pad(width / 2.0, width / 2.0).round(radius - width / 2.0), self.paint(c), width, None) };
    }

    pub fn circle(&self, x: f32, y: f32, radius: f32, c: Color) {
        let e = D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: radius, radiusY: radius };
        unsafe { self.rt.FillEllipse(&e, self.paint(c)) };
    }

    pub fn line(&self, x: f32, y: f32, to_x: f32, to_y: f32, width: f32, c: Color) {
        unsafe { self.rt.DrawLine(Vector2 { X: x, Y: y }, Vector2 { X: to_x, Y: to_y }, self.paint(c), width, None) };
    }

    /// A closed shape: where it begins, and curves of two handles and an end each.
    pub fn shape(&self, from: (f32, f32), curves: &[[(f32, f32); 3]], fill: Color, width: f32, edge: Color) {
        let at = |(x, y)| Vector2 { X: x, Y: y };
        let draw = || -> Result<()> {
            unsafe {
                let shape = self.rt.GetFactory()?.CreatePathGeometry()?;
                let pen = shape.Open()?;
                pen.BeginFigure(at(from), D2D1_FIGURE_BEGIN_FILLED);
                for c in curves {
                    pen.AddBezier(&D2D1_BEZIER_SEGMENT { point1: at(c[0]), point2: at(c[1]), point3: at(c[2]) });
                }
                pen.EndFigure(D2D1_FIGURE_END_CLOSED);
                pen.Close()?;
                self.rt.FillGeometry(&shape, self.paint(fill), None);
                self.rt.DrawGeometry(&shape, self.paint(edge), width, None);
                Ok(())
            }
        };
        let _ = draw();
    }

    /// A picture that fills the box and is cropped to it.
    pub fn image(&self, r: Rect, radius: f32, bitmap: &ID2D1Bitmap) {
        unsafe {
            let size = bitmap.GetSize();
            let scale = (r.w / size.width).max(r.h / size.height);
            let at = Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: r.x + (r.w - size.width * scale) / 2.0,
                M32: r.y + (r.h - size.height * scale) / 2.0,
            };
            let how = D2D1_BITMAP_BRUSH_PROPERTIES { interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, ..Default::default() };
            if let Ok(brush) = self.rt.CreateBitmapBrush(bitmap, Some(&how), None) {
                brush.SetTransform(&at);
                self.rt.FillRoundedRectangle(&r.round(radius), &brush);
            }
        }
    }

    /// A box that changes its colour from the top to the bottom.
    pub fn shade(&self, r: Rect, radius: f32, top: Color, bottom: Color) {
        self.blend(r, radius, &[top, bottom], (r.x, r.foot()));
    }

    /// The same from the left to the right, through any number of colours.
    pub fn across(&self, r: Rect, radius: f32, colours: &[Color]) {
        self.blend(r, radius, colours, (r.end(), r.y));
    }

    fn blend(&self, r: Rect, radius: f32, colours: &[Color], (x, y): (f32, f32)) {
        let last = (colours.len() - 1) as f32;
        let stop = |(i, c): (usize, &Color)| D2D1_GRADIENT_STOP { position: i as f32 / last, color: *c };
        let stops: Vec<_> = colours.iter().enumerate().map(stop).collect();
        let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2 { X: r.x, Y: r.y }, endPoint: Vector2 { X: x, Y: y } };
        unsafe {
            let Ok(stops) = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            if let Ok(brush) = self.rt.CreateLinearGradientBrush(&line, None, &stops) {
                self.rt.FillRoundedRectangle(&r.round(radius), &brush);
            }
        }
    }

    /// A picture stretched over the box.
    pub fn stretch(&self, r: Rect, bitmap: &ID2D1Bitmap, strength: f32) {
        unsafe { self.rt.DrawBitmap(bitmap, Some(&r.d2d()), strength, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
    }

    /// Like `clip`, with round corners. Ends with `unround`.
    pub fn round_clip(&self, r: Rect, radius: f32) {
        let shape = unsafe { self.rt.GetFactory().and_then(|f| f.CreateRoundedRectangleGeometry(&r.round(radius))) };
        self.layer(r, shape.ok(), 1.0);
    }

    /// Everything until `unround` is this solid.
    pub fn veil(&self, opacity: f32) {
        self.layer(Rect::new(-1e6, -1e6, 2e6, 2e6), None, opacity);
    }

    fn layer(&self, r: Rect, shape: Option<ID2D1RoundedRectangleGeometry>, opacity: f32) {
        unsafe {
            let how = D2D1_LAYER_PARAMETERS {
                contentBounds: r.d2d(),
                geometricMask: std::mem::ManuallyDrop::new(shape.and_then(|s| s.cast().ok())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity,
                ..Default::default()
            };
            self.rt.PushLayer(&how, None);
            drop(std::mem::ManuallyDrop::into_inner(how.geometricMask));
        }
    }

    pub fn unround(&self) {
        unsafe { self.rt.PopLayer() };
    }

    pub fn clip(&self, r: Rect) {
        unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
    }

    pub fn unclip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() };
    }

    fn format(&self, f: Font, icons: bool) -> Result<IDWriteTextFormat> {
        let key = ((f.size * 8.0) as u32, f.weight, icons as u8);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Ok(f.clone());
        }
        // The variable font exists since Windows 11; both hand Arabic letters over to Segoe UI.
        let name = if icons {
            w!("Segoe Fluent Icons")
        } else if f.size >= 20.0 {
            w!("Segoe UI Variable Display")
        } else {
            w!("Segoe UI Variable Text")
        };
        let format = unsafe {
            self.write.CreateTextFormat(
                name,
                None,
                DWRITE_FONT_WEIGHT(f.weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                f.size,
                w!("ar"),
            )?
        };
        self.formats.borrow_mut().insert(key, format.clone());
        Ok(format)
    }

    pub fn layout(&self, text: &str, f: Font, side: Side, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        let rtl = is_arabic(text);
        let text: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let l = self.write.CreateTextLayout(&text, &self.format(f, false)?, w.max(0.0), h.max(0.0))?;
            if rtl {
                l.SetReadingDirection(DWRITE_READING_DIRECTION_RIGHT_TO_LEFT)?;
            }
            l.SetTextAlignment(match side {
                Side::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Side::Right if rtl => DWRITE_TEXT_ALIGNMENT_LEADING,
                Side::Left if !rtl => DWRITE_TEXT_ALIGNMENT_LEADING,
                _ => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            l.SetWordWrapping(if f.wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
            if f.wrap {
                l.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, f.size * 1.6, f.size * 1.2)?;
            } else {
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                l.SetTrimming(&trim, &self.write.CreateEllipsisTrimmingSign(&l)?)?;
            }
            Ok(l)
        }
    }

    /// One line in the middle of the box's height, or wrapped lines from its top.
    pub fn text(&self, r: Rect, text: &str, f: Font, side: Side, c: Color) {
        let Ok(l) = self.layout(self.say(text), f, side, r.w, r.h) else { return };
        unsafe {
            if !f.wrap {
                let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
            self.rt.DrawTextLayout(Vector2 { X: r.x, Y: r.y }, &l, self.paint(c), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        }
    }

    /// A finished layout at this place.
    pub fn place(&self, l: &IDWriteTextLayout, x: f32, y: f32, c: Color) {
        unsafe { self.rt.DrawTextLayout(Vector2 { X: x, Y: y }, l, self.paint(c), D2D1_DRAW_TEXT_OPTIONS_NONE) };
    }

    /// Width and height of the text when it may be `w` wide.
    pub fn measure(&self, text: &str, f: Font, w: f32) -> (f32, f32) {
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Ok(l) = self.layout(self.say(text), f, Side::Left, w, 1e5) {
            let _ = unsafe { l.GetMetrics(&mut m) };
        }
        (m.widthIncludingTrailingWhitespace.ceil(), m.height)
    }

    pub fn width(&self, text: &str, f: Font) -> f32 {
        self.measure(text, f, 1e5).0
    }

    fn say<'a>(&self, text: &'a str) -> &'a str {
        if self.words.get() { crate::lang::tr(text) } else { text }
    }

    /// A symbol from Windows' own icon font.
    pub fn icon(&self, r: Rect, symbol: char, size: f32, c: Color) {
        let mut text = [0u16; 2];
        let text = symbol.encode_utf16(&mut text);
        unsafe {
            let Ok(l) = self.format(font(size), true).and_then(|f| self.write.CreateTextLayout(text, &f, r.w, r.h)) else { return };
            let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            self.rt.DrawTextLayout(Vector2 { X: r.x, Y: r.y }, &l, self.paint(c), D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
    }

    /// A picture from pixels in memory (BGRA, colours already multiplied by alpha).
    pub fn bitmap(&self, w: u32, h: u32, pixels: &[u8]) -> Result<ID2D1Bitmap> {
        let how = D2D1_BITMAP_PROPERTIES { pixelFormat: BGRA, dpiX: 96.0, dpiY: 96.0 };
        unsafe { self.rt.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(pixels.as_ptr() as _), w * 4, &how) }
    }
}

const BGRA: D2D1_PIXEL_FORMAT = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };

/// Draws on a picture in memory and hands over its device context, for Windows to show it.
pub fn offscreen<T>(w: u32, h: u32, scale: f32, draw: impl FnOnce(&Canvas), then: impl FnOnce(HDC, &[u8]) -> T) -> Result<T> {
    unsafe {
        let header =
            BITMAPINFOHEADER { biSize: 40, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, ..Default::default() };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, bitmap.into());
        let work = || -> Result<()> {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            // Without the graphics card: this also runs in the middle of a game.
            let how = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: BGRA,
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                ..Default::default()
            };
            let rt = factory.CreateDCRenderTarget(&how)?;
            rt.BindDC(dc, &RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 })?;
            let canvas = Canvas::new(rt.cast()?)?;
            canvas.rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            canvas.rt.BeginDraw();
            canvas.rt.Clear(Some(&Color::default()));
            draw(&canvas);
            canvas.rt.EndDraw(None, None)
        };
        let done = work().map(|_| {
            let _ = GdiFlush();
            then(dc, std::slice::from_raw_parts(bits as *const u8, w as usize * h as usize * 4))
        });
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap.into());
        done
    }
}

/// The window's own picture, swapped onto the screen when it is complete.
pub struct Surface {
    pub device: ID3D11Device,
    pub canvas: Canvas,
    pub context: ID2D1DeviceContext,
    swap: IDXGISwapChain1,
    pub scale: f32,
}

impl Surface {
    pub fn new(hwnd: HWND, scale: f32) -> Result<Surface> {
        unsafe {
            let mut device = None;
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            let make = |kind, flags, device: &mut Option<ID3D11Device>| {
                D3D11CreateDevice(None, kind, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(device), None, None)
            };
            make(D3D_DRIVER_TYPE_HARDWARE, flags, &mut device)
                .or_else(|_| make(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT, &mut device))?;
            let device = device.unwrap();
            // The editor decodes video on the same device from another thread.
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let dxgi: IDXGIDevice = device.cast()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)?;
            let context = factory.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                ..Default::default()
            };
            let owner: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let swap = owner.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
            let _ = dxgi.cast::<IDXGIDevice1>()?.SetMaximumFrameLatency(1);
            context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let mut s = Surface { device, canvas: Canvas::new(context.cast()?)?, context, swap, scale };
            s.resize(scale)?;
            Ok(s)
        }
    }

    /// Follows the window's new size.
    pub fn resize(&mut self, scale: f32) -> Result<()> {
        unsafe {
            self.scale = scale;
            self.context.SetTarget(None);
            self.swap.ResizeBuffers(0, 0, 0, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            let back: IDXGISurface = self.swap.GetBuffer(0)?;
            let how = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            self.context.SetTarget(&self.context.CreateBitmapFromDxgiSurface(&back, Some(&how))?);
            self.context.SetDpi(96.0 * scale, 96.0 * scale);
            Ok(())
        }
    }

    pub fn size(&self) -> Rect {
        let s = unsafe { self.context.GetSize() };
        Rect::new(0.0, 0.0, s.width, s.height)
    }

    pub fn begin(&self, background: Color) {
        unsafe {
            self.context.BeginDraw();
            self.context.Clear(Some(&background));
        }
    }

    pub fn show(&self) -> Result<()> {
        unsafe {
            self.context.EndDraw(None, None)?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    /// Like `Canvas::image`, with each colour changed by this matrix first.
    pub fn coloured(&self, r: Rect, radius: f32, bitmap: &ID2D1Bitmap, matrix: &[[f32; 4]; 5]) -> Result<()> {
        unsafe {
            let made = self.context.CreateEffect(&CLSID_D2D1ColorMatrix)?;
            made.SetInput(0, bitmap, true);
            let bytes: Vec<u8> = matrix.as_flattened().iter().flat_map(|v| v.to_le_bytes()).collect();
            made.SetValue(D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32, D2D1_PROPERTY_TYPE_UNKNOWN, &bytes)?;
            let size = bitmap.GetSize();
            let mut before = Matrix3x2::identity();
            self.context.GetTransform(&mut before);
            let to = Matrix3x2 { M11: r.w / size.width, M22: r.h / size.height, M31: r.x, M32: r.y, ..Matrix3x2::identity() };
            self.canvas.round_clip(r, radius);
            self.context.SetTransform(&(to * before));
            self.context.DrawImage(&made.GetOutput()?, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            self.context.SetTransform(&before);
            self.canvas.unround();
            Ok(())
        }
    }

    /// A video frame decoded on this device, without copying it.
    pub fn video(&self, texture: &ID3D11Texture2D) -> Result<ID2D1Bitmap> {
        let how = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        unsafe { self.context.CreateBitmapFromDxgiSurface(&texture.cast::<IDXGISurface>()?, Some(&how))?.cast() }
    }
}
