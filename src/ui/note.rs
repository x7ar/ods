//! A short note above everything, a game included. Clicks go through it and recordings do not show it.
use crate::ui::gfx::*;
use crate::ui::pictures::{Pixels, decode, logo};
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::SeqCst};
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::GUID_WICPixelFormat32bppPBGRA;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

const W: f32 = 372.0;
const H: f32 = 76.0;
/// How long it takes to come and go, and how long it is there in all, in seconds.
const MOVE: f32 = 0.35;
const STAY: f32 = 4.2;

/// Counts the notes. Only the newest one is shown.
static LAST: AtomicU32 = AtomicU32::new(0);
/// The window of the one that is there now.
static THERE: AtomicIsize = AtomicIsize::new(0);

/// Says that a clip was saved, the way consoles show an achievement. `what` is which one.
pub fn show(what: String) {
    static ONE: Mutex<()> = Mutex::new(());
    let turn = LAST.fetch_add(1, SeqCst) + 1;
    // Wakes the one before, which then sees that its time is over.
    let _ = unsafe { PostMessageW(Some(HWND(THERE.load(SeqCst) as _)), WM_NULL, WPARAM(0), LPARAM(0)) };
    std::thread::spawn(move || {
        let _one = ONE.lock();
        if LAST.load(SeqCst) != turn {
            return;
        }
        // For the picture of the cup.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if let Err(e) = run(&what, turn) {
            crate::log(&format!("note: {e}"));
        }
    });
}

fn draw(c: &Canvas, what: &str) {
    let bitmap = |(w, h, pixels): Pixels| c.bitmap(w, h, &pixels).ok();
    let cup = decode(include_bytes!("../../assets/trophy.png"), 192, &GUID_WICPixelFormat32bppPBGRA).ok().and_then(bitmap);
    let picture = |r: Rect, b: &Option<ID2D1Bitmap>| {
        if let Some(b) = b {
            // Made much smaller, a picture is only smooth if every pixel of it counts.
            let _ =
                c.rt.cast::<ID2D1DeviceContext>()
                    .map(|d| unsafe { d.DrawBitmap(b, Some(&r.d2d()), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None) });
        }
    };
    c.words.set(true);
    let mut r = Rect::new(0.0, 0.0, W, H);
    c.shade(r, 3.0, rgb(0xf4f5f8), rgb(0xd6d8df));
    r = r.pad(8.0, 8.0);
    let sign = r.left(60.0);
    c.fill(sign, 2.0, rgb(0x0c0d12));
    picture(sign.pad(3.0, 3.0), &cup);
    r.left(14.0);
    picture(r.right(48.0).middle(40.0, 40.0), &bitmap((64, 64, logo(64))));
    let mut line = r.pad(0.0, 3.0);
    c.text(line.top(30.0), "انحفظ المقطع!", font(20.0), Side::Left, rgb(0x15161b));
    picture(line.left(22.0).middle(22.0, 22.0), &cup);
    line.left(6.0);
    c.text(line, what, font(15.0), Side::Left, rgb(0x2b2d36));
}

fn run(what: &str, turn: u32) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: w!("recorder-note"), ..Default::default() };
        RegisterClassW(&class);
        let scale = GetDpiForSystem() as f32 / 96.0;
        let size = SIZE { cx: (W * scale) as i32, cy: (H * scale) as i32 };
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let x = GetSystemMetrics(SM_CXSCREEN) - size.cx - 24;
        let hwnd = CreateWindowExW(style, class.lpszClassName, None, WS_POPUP, x, 24, size.cx, size.cy, None, None, Some(instance), None)?;
        THERE.store(hwnd.0 as isize, SeqCst);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let done = offscreen(
            size.cx as u32,
            size.cy as u32,
            scale,
            |c| draw(c, what),
            |dc, _| {
                let start = Instant::now();
                loop {
                    let mut msg = MSG::default();
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    let t = start.elapsed().as_secs_f32();
                    // From 0, gone, to 1, in its place. It slows down as it arrives.
                    let part = (t.min(STAY - t) / MOVE).clamp(0.0, 1.0);
                    let there = 1.0 - (1.0 - part).powi(3);
                    let how = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        SourceConstantAlpha: (there * 255.0) as u8,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                        ..Default::default()
                    };
                    let at = POINT { x: x + ((1.0 - there) * 60.0 * scale) as i32, y: 24 };
                    let from = POINT::default();
                    UpdateLayeredWindow(hwnd, None, Some(&at), Some(&size), Some(dc), Some(&from), COLORREF(0), Some(&how), ULW_ALPHA)?;
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    if t >= STAY || LAST.load(SeqCst) != turn {
                        return Ok(());
                    }
                    // Nothing moves in between, so it costs nothing then. Messages are still answered at
                    // once: other programs may wait for that.
                    let wait = if part < 1.0 { 0.012 } else { STAY - MOVE - t };
                    MsgWaitForMultipleObjects(None, false, (wait.max(0.005) * 1000.0) as u32, QS_ALLINPUT);
                }
            },
        );
        THERE.store(0, SeqCst);
        let _ = DestroyWindow(hwnd);
        done?
    }
}
