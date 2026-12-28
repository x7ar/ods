//! A short note above everything, a game included. Clicks go through it and recordings do not show it.
use crate::ui::gfx::*;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

const W: f32 = 344.0;
const H: f32 = 76.0;
/// How long it takes to come and go, and how long it is there in all, in seconds.
const MOVE: f32 = 0.35;
const STAY: f32 = 4.2;

/// Says that a clip was saved, the way consoles show an achievement. `what` is which one.
pub fn show(what: String, accent: u32) {
    std::thread::spawn(move || {
        if let Err(e) = run(&what, rgb(accent)) {
            crate::log(&format!("note: {e}"));
        }
    });
}

/// A cup in a box of 44 by 44.
fn cup(c: &Canvas, x: f32, y: f32, color: Color) {
    let part = |dx: f32, dy: f32, w: f32, h: f32| Rect::new(x + dx, y + dy, w, h);
    c.frame(part(7.0, 10.0, 30.0, 11.0), 5.5, 2.4, color);
    c.fill(part(12.0, 7.0, 20.0, 12.0), 2.0, color);
    c.circle(x + 22.0, y + 18.0, 10.0, color);
    c.fill(part(20.0, 26.0, 4.0, 7.0), 0.0, color);
    c.fill(part(14.0, 32.5, 16.0, 4.0), 1.5, color);
    c.fill(part(16.0, 10.0, 2.6, 10.0), 1.3, fade(rgb(0xffffff), 0.55));
}

fn draw(c: &Canvas, what: &str, accent: Color) {
    c.words.set(true);
    let mut r = Rect::new(0.0, 0.0, W, H);
    c.fill(r, H / 2.0, fade(rgb(0x14151a), 0.95));
    c.frame(r, H / 2.0, 1.0, fade(rgb(0xffffff), 0.12));
    r.right(10.0);
    let sign = r.right(56.0);
    c.circle(sign.x + 28.0, H / 2.0, 28.0, fade(accent, 0.18));
    cup(c, sign.x + 6.0, H / 2.0 - 22.0, accent);
    r.right(14.0);
    r.left(26.0);
    let mut r = r.middle(r.w, 48.0);
    c.text(r.top(26.0), "انحفظ المقطع", font(16.5).heavy(), Side::Right, rgb(0xffffff));
    c.text(r, what, font(14.0), Side::Right, rgb(0xb9bcc8));
}

fn run(what: &str, accent: Color) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: w!("recorder-note"), ..Default::default() };
        RegisterClassW(&class);
        let scale = GetDpiForSystem() as f32 / 96.0;
        let size = SIZE { cx: (W * scale) as i32, cy: (H * scale) as i32 };
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let x = GetSystemMetrics(SM_CXSCREEN) - size.cx - 24;
        let hwnd = CreateWindowExW(style, class.lpszClassName, None, WS_POPUP, x, 24, size.cx, size.cy, None, None, Some(instance), None)?;
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let done = offscreen(
            size.cx as u32,
            size.cy as u32,
            scale,
            |c| draw(c, what, accent),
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
                    if t >= STAY {
                        return Ok(());
                    }
                    // Nothing moves in between, so it costs nothing then.
                    let wait = if part < 1.0 { 0.012 } else { STAY - MOVE - t };
                    std::thread::sleep(Duration::from_secs_f32(wait.max(0.005)));
                }
            },
        );
        let _ = DestroyWindow(hwnd);
        done?
    }
}
