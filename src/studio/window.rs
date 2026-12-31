//! The window of another program, or a whole screen, as a picture for the layers.
use crate::record::audio::processes;
use crate::record::hdr::{self, Light, Tone};
use crate::record::screens::{CHANGES, Screen, compositor, screens};
use std::sync::atomic::Ordering::Relaxed;
use windows::Foundation::TimeSpan;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::*;
use windows::Win32::System::WinRT::Graphics::Capture::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// What a whole screen is called, before its number.
pub const SCREEN: &str = "screen:";
/// The screen that such a name means.
pub fn screen(name: &str) -> Option<Screen> {
    let at = name.strip_prefix(SCREEN)?.parse::<usize>().ok()?.checked_sub(1)?;
    screens().into_iter().nth(at)
}

pub struct Window {
    /// Nothing for a screen.
    hwnd: Option<HWND>,
    device: IDirect3DDevice,
    /// Of a screen in HDR.
    // shortcut: a game in HDR as a window of its own is cut off at ordinary white; choose its screen instead.
    light: Option<Light>,
    tone: Option<Tone>,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    /// Who drew the desktop as it began, and the number of changes to the screens before.
    compositor: Option<u32>,
    changes: u32,
    /// The newest picture. The pool does not use its texture again while this is here.
    frame: Option<Direct3D11CaptureFrame>,
}

/// The largest window of a program that can be seen.
fn find(exe: &str) -> Option<HWND> {
    unsafe extern "system" fn add(h: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let (mut pid, mut r) = (0, RECT::default());
            GetWindowThreadProcessId(h, Some(&mut pid));
            if IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() && GetWindowRect(h, &mut r).is_ok() {
                (*(out.0 as *mut Vec<(HWND, u32, i64)>)).push((h, pid, (r.right - r.left) as i64 * (r.bottom - r.top) as i64));
            }
        }
        true.into()
    }
    let mut all: Vec<(HWND, u32, i64)> = vec![];
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&mut all as *mut _ as isize)) };
    let procs = processes();
    let of = |pid: u32| procs.iter().any(|p| p.0 == pid && p.2.eq_ignore_ascii_case(exe));
    all.into_iter().filter(|w| of(w.1)).max_by_key(|w| w.2).map(|w| w.0)
}

impl Window {
    pub fn open(device: &ID3D11Device, name: &str) -> Result<Window> {
        let missing = || Error::new(E_INVALIDARG, "no such window");
        let (compositor, changes) = (compositor(), CHANGES.load(Relaxed));
        unsafe {
            let make = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let (item, hwnd, light): (GraphicsCaptureItem, _, _) = if name.starts_with(SCREEN) {
                let monitor = screen(name).ok_or_else(missing)?.monitor;
                (make.CreateForMonitor(HMONITOR(monitor as _))?, None, hdr::light(monitor))
            } else {
                let hwnd = find(name).ok_or_else(missing)?;
                (make.CreateForWindow(hwnd)?, Some(hwnd), None)
            };
            let on = device;
            let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
            let size = item.Size()?;
            let tone = light.map(|l| Tone::new(on, (size.Width as u32, size.Height as u32), l)).transpose()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, hdr::format(light), 3, size)?;
            let session = pool.CreateCaptureSession(&item)?;
            session.SetIsBorderRequired(false)?;
            session.SetIsCursorCaptureEnabled(false)?;
            session.SetMinUpdateInterval(TimeSpan { Duration: 300_000 })?;
            session.StartCapture()?;
            Ok(Window { hwnd, device, light, tone, pool, session, size, compositor, changes, frame: None })
        }
    }

    /// Whether the window is still there and has a picture, which a minimised one does not.
    pub fn there(&self) -> bool {
        let same =
            compositor().is_none_or(|c| self.compositor == Some(c)) && (self.hwnd.is_some() || self.changes == CHANGES.load(Relaxed));
        same && self.hwnd.is_none_or(|h| unsafe { IsWindow(Some(h)).as_bool() && !IsIconic(h).as_bool() })
    }

    /// The newest picture, if there is one that was not asked for before.
    pub fn next(&mut self) -> Option<ID3D11Texture2D> {
        let mut new = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            if let Some(old) = new.replace(f) {
                let _ = old.Close();
            }
        }
        let f = new?;
        let size = f.ContentSize().ok()?;
        if size != self.size && size.Width > 0 && size.Height > 0 {
            self.size = size;
            let _ = f.Close();
            let _ = self.pool.Recreate(&self.device, hdr::format(self.light), 3, size);
            return None;
        }
        let texture = unsafe { f.Surface().ok()?.cast::<IDirect3DDxgiInterfaceAccess>().ok()?.GetInterface().ok()? };
        let texture = match &self.tone {
            Some(t) => t.ordinary(&texture).ok(),
            None => Some(texture),
        };
        if let Some(old) = self.frame.replace(f) {
            let _ = old.Close();
        }
        texture
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
