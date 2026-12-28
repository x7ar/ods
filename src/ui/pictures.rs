//! Small pictures of screens and recordings, made by a thread of their own.
use crate::ui::gfx::{Canvas, Rect};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use windows::Win32::Foundation::{HWND, SIZE};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, PROPBAG2};
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::{VARIANT, VT_R4};
use windows::Win32::UI::Shell::*;
use windows::core::*;

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Pic {
    Screen(usize),
    /// The sign of a program.
    App(PathBuf),
    /// A recording and its size, which changes while it is being written.
    Clip(PathBuf, u64),
}

/// Width, height and BGRA.
pub type Pixels = (u32, u32, Vec<u8>);

struct Made {
    pic: Pic,
    pixels: Option<Pixels>,
    glow: Option<Pixels>,
    seconds: Option<f64>,
}

#[derive(Default)]
struct Slot {
    asked: bool,
    bitmap: Option<ID2D1Bitmap>,
    glow: Option<ID2D1Bitmap>,
    seconds: Option<f64>,
}

pub struct Pictures {
    ask: mpsc::Sender<Pic>,
    made: Arc<Mutex<Vec<Made>>>,
    slots: HashMap<Pic, Slot>,
}

impl Pictures {
    pub fn new(hwnd: HWND) -> Pictures {
        let (ask, asked) = mpsc::channel::<Pic>();
        let made = Arc::<Mutex<Vec<Made>>>::default();
        std::thread::spawn({
            let (made, hwnd) = (made.clone(), hwnd.0 as isize);
            move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                for pic in asked {
                    let (pixels, seconds) = match &pic {
                        Pic::Screen(i) => (screen(*i), None),
                        Pic::App(path) => (image(path, 64, SIIGBF_ICONONLY, true), None),
                        Pic::Clip(path, _) => (
                            image(path, 480, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK, false),
                            crate::record::mp4::info(path).map(|i| i.seconds),
                        ),
                    };
                    let glow = pixels.as_ref().filter(|_| matches!(pic, Pic::Screen(_))).map(glow);
                    made.lock().unwrap().push(Made { pic, pixels, glow, seconds });
                    let _ = unsafe { InvalidateRect(Some(HWND(hwnd as _)), None, false) };
                }
            }
        });
        Pictures { ask, made, slots: HashMap::new() }
    }

    /// The picture and the length of a recording, as far as they are known yet.
    pub fn get(&mut self, pic: &Pic) -> (Option<ID2D1Bitmap>, Option<f64>) {
        if !self.slots.contains_key(pic) {
            // Enough for several screens full; older ones are made again when needed.
            if self.slots.len() > 200 {
                self.slots.clear();
            }
            self.refresh(pic.clone());
        }
        self.slots.get(pic).map_or((None, None), |s| (s.bitmap.clone(), s.seconds))
    }

    /// The light a screen throws around itself, for a box from `halo`.
    pub fn glow(&self, pic: &Pic) -> Option<ID2D1Bitmap> {
        self.slots.get(pic)?.glow.clone()
    }

    pub fn refresh(&mut self, pic: Pic) {
        let slot = self.slots.entry(pic.clone()).or_default();
        if !std::mem::replace(&mut slot.asked, true) {
            let _ = self.ask.send(pic);
        }
    }

    pub fn collect(&mut self, canvas: &Canvas) {
        for m in std::mem::take(&mut *self.made.lock().unwrap()) {
            let slot = self.slots.entry(m.pic).or_default();
            slot.asked = false;
            slot.seconds = m.seconds;
            if let Some((w, h, pixels)) = m.pixels {
                slot.bitmap = canvas.bitmap(w, h, &pixels).ok();
            }
            if let Some((w, h, pixels)) = m.glow {
                slot.glow = canvas.bitmap(w, h, &pixels).ok();
            }
        }
    }

    pub fn clear(&mut self) {
        self.slots.clear();
    }
}

/// The pixels of a picture file, at most `most` along its longer side. `format` is one of WIC's with
/// four bytes for each pixel, BGRA.
pub fn decode(file: &[u8], most: u32, format: &GUID) -> Result<Pixels> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = wic.CreateStream()?;
        stream.InitializeFromMemory(file)?;
        let from = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = from.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let less = (most as f32 / w.max(h).max(1) as f32).min(1.0);
        let small = wic.CreateBitmapScaler()?;
        let (w, h) = (((w as f32 * less) as u32).max(1), ((h as f32 * less) as u32).max(1));
        small.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
        let to = wic.CreateFormatConverter()?;
        to.Initialize(&small, format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        to.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
        Ok((w, h, pixels))
    }
}

/// A picture without transparency as a JPEG file, at most `most` along its longer side.
pub fn jpeg((w, h, pixels): &Pixels, most: u32) -> Result<Vec<u8>> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let from = wic.CreateBitmapFromMemory(*w, *h, &GUID_WICPixelFormat32bppBGR, w * 4, pixels)?;
        let less = (most as f32 / (*w).max(*h).max(1) as f32).min(1.0);
        let small = wic.CreateBitmapScaler()?;
        let (w, h) = (((*w as f32 * less) as u32).max(1), ((*h as f32 * less) as u32).max(1));
        small.Initialize(&from, w, h, WICBitmapInterpolationModeLinear)?;
        let out = CreateStreamOnHGlobal(Default::default(), true)?;
        let file = wic.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
        file.Initialize(&out, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        let mut options = None;
        file.CreateNewFrame(&mut frame, &mut options)?;
        let frame = frame.ok_or(Error::from(windows::Win32::Foundation::E_FAIL))?;
        if let Some(o) = &options {
            let quality = PROPBAG2 { pstrName: PWSTR(w!("ImageQuality").as_ptr() as _), ..Default::default() };
            let mut value = VARIANT::default();
            let inner = &mut *value.Anonymous.Anonymous;
            (inner.vt, inner.Anonymous.fltVal) = (VT_R4, 0.75);
            o.Write(1, &quality, &value)?;
        }
        frame.Initialize(options.as_ref())?;
        frame.SetSize(w, h)?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut format)?;
        frame.WriteSource(&small, std::ptr::null())?;
        frame.Commit()?;
        file.Commit()?;
        let mut size = 0;
        out.Seek(0, STREAM_SEEK_END, Some(&mut size))?;
        out.Seek(0, STREAM_SEEK_SET, None)?;
        let (mut bytes, mut read) = (vec![0u8; size as usize], 0);
        out.Read(bytes.as_mut_ptr() as _, size as u32, Some(&mut read)).ok()?;
        bytes.truncate(read as usize);
        Ok(bytes)
    }
}

/// The program's icon as BGRA, line after line from the top. The file has these sizes as plain
/// pixels: 16, 20, 24, 32, 40, 48 and 64.
pub fn logo(size: usize) -> Vec<u8> {
    let file = include_bytes!("../../assets/icon.ico");
    let entry = file[6..].as_chunks::<16>().0.iter().find(|e| e[0] as usize == size).expect("a size from the icon file");
    let from = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize + 40;
    file[from..from + size * size * 4].chunks(size * 4).rev().flatten().copied().collect()
}

/// The picture inside a glow, and the empty space around it that the light spreads over.
const INNER: (usize, usize) = (48, 27);
const AROUND: usize = 16;

/// Where the glow of a picture goes.
pub fn halo(r: Rect) -> Rect {
    r.pad(-r.w * AROUND as f32 / INNER.0 as f32, -r.h * AROUND as f32 / INNER.1 as f32)
}

/// A tiny, very blurred copy of a picture that fades out around it.
pub fn glow((w, h, from): &Pixels) -> Pixels {
    let (width, height) = (INNER.0 + 2 * AROUND, INNER.1 + 2 * AROUND);
    let mut now = vec![[0f32; 4]; width * height];
    for y in 0..INNER.1 {
        for x in 0..INNER.0 {
            // Four points of each field are plenty for something this blurred.
            for (dx, dy) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
                let (px, py) = ((x * 4 + dx) * *w as usize / (INNER.0 * 4), (y * 4 + dy) * *h as usize / (INNER.1 * 4));
                let at = (py * *w as usize + px) * 4;
                let to = &mut now[(y + AROUND) * width + x + AROUND];
                (0..4).for_each(|c| to[c] += from.get(at + c).map_or(0.0, |v| *v as f32 / 4.0));
            }
        }
    }
    // Three plain averages in each direction come close to a real blur.
    let blur = |list: &[[f32; 4]], step: usize, n: usize| {
        const R: isize = 4;
        let mut out = vec![[0f32; 4]; list.len()];
        for (i, o) in out.iter_mut().enumerate() {
            let (at, first) = ((i / step % n) as isize, i - i / step % n * step);
            for k in (at - R).max(0)..=(at + R).min(n as isize - 1) {
                (0..4).for_each(|c| o[c] += list[first + k as usize * step][c] / (2 * R + 1) as f32);
            }
        }
        out
    };
    for _ in 0..3 {
        now = blur(&now, 1, width);
        now = blur(&now, width, height);
    }
    (width as u32, height as u32, now.into_iter().flatten().map(|v| v as u8).collect())
}

fn screen(index: usize) -> Option<Pixels> {
    let r = crate::record::screens::screens().get(index)?.rect;
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let small = (960, 960 * h / w.max(1));
    unsafe {
        let dc = GetDC(None);
        let bitmap = CreateCompatibleBitmap(dc, small.0, small.1);
        let to = CreateCompatibleDC(Some(dc));
        let old = SelectObject(to, bitmap.into());
        SetStretchBltMode(to, HALFTONE);
        let _ = StretchBlt(to, 0, 0, small.0, small.1, Some(dc), r.left, r.top, w, h, SRCCOPY);
        SelectObject(to, old);
        let _ = DeleteDC(to);
        let done = pixels(dc, bitmap, false);
        ReleaseDC(None, dc);
        done
    }
}

fn image(path: &Path, size: i32, how: SIIGBF, clear: bool) -> Option<Pixels> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let bitmap = item.GetImage(SIZE { cx: size, cy: if clear { size } else { size * 9 / 16 } }, how).ok()?;
        let dc = GetDC(None);
        let done = pixels(dc, bitmap, clear);
        ReleaseDC(None, dc);
        done
    }
}

/// Takes the pixels out of a Windows bitmap and deletes it. `clear`: parts of it may be transparent.
fn pixels(dc: HDC, bitmap: HBITMAP, clear: bool) -> Option<Pixels> {
    unsafe {
        let mut b = BITMAP::default();
        let known = GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as _)) != 0;
        let (w, h) = (b.bmWidth, b.bmHeight.abs());
        let header = BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() };
        let mut info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut out = vec![0u8; (w * h * 4).max(0) as usize];
        let done = known && GetDIBits(dc, bitmap, 0, h as u32, Some(out.as_mut_ptr() as _), &mut info, DIB_RGB_COLORS) != 0;
        let _ = DeleteObject(bitmap.into());
        if !clear {
            out.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        done.then_some((w as u32, h as u32, out))
    }
}
