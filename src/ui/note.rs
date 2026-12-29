//! A short note above everything, a game included. Clicks go through it and recordings do not show it.
use crate::config::Config;
use crate::ui::ACCENTS;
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

/// What notes say first.
pub const SAVED: &str = "انحفظ المقطع!";
pub const STARTED: &str = "بدأ التسجيل";
pub const STOPPED: &str = "انتهى التسجيل";
pub const MISSING: &str = "اللعبة ما تتسجل!";

/// The looks a note can have, with their sizes.
pub const LOOKS: [(&str, (f32, f32)); 5] =
    [("كأس", (372.0, 76.0)), ("كبسولة", (350.0, 68.0)), ("بطاقة", (330.0, 82.0)), ("شريط", (372.0, 44.0)), ("صغير", (188.0, 38.0))];
/// Where it can be: to the right (1), in the middle or to the left, and whether at the top.
pub const PLACES: [(&str, i32, bool); 6] = [
    ("فوق يمين", 1, true),
    ("فوق بالنص", 0, true),
    ("فوق يسار", -1, true),
    ("تحت يمين", 1, false),
    ("تحت بالنص", 0, false),
    ("تحت يسار", -1, false),
];
/// From the edge of the screen.
const GAP: i32 = 24;

/// How long it takes to come and go, and how long it is there in all, in seconds.
const MOVE: f32 = 0.35;
const STAY: f32 = 4.2;

/// Counts the notes. Only the newest one is shown.
static LAST: AtomicU32 = AtomicU32::new(0);
/// The window of the one that is there now.
static THERE: AtomicIsize = AtomicIsize::new(0);

/// Says that something happened, the way games show an achievement.
pub fn show(title: &'static str, what: String, cfg: &Config) {
    let note = Note { title, what, look: cfg.note_look as usize, accent: rgb(ACCENTS[cfg.accent as usize]) };
    let place = PLACES[cfg.note_place as usize % PLACES.len()];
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
        if let Err(e) = run(&note, place, turn) {
            crate::log(&format!("note: {e}"));
        }
    });
}

pub struct Note {
    pub title: &'static str,
    pub what: String,
    /// Index into `LOOKS`.
    pub look: usize,
    pub accent: Color,
}

impl Note {
    /// Fills a box of the look's size.
    pub fn draw(&self, c: &Canvas) {
        let bitmap = |(w, h, pixels): Pixels| c.bitmap(w, h, &pixels).ok();
        let cup = || decode(include_bytes!("../../assets/trophy.png"), 192, &GUID_WICPixelFormat32bppPBGRA).ok().and_then(bitmap);
        let picture = |r: Rect, b: &Option<ID2D1Bitmap>| {
            if let Some(b) = b {
                // Made much smaller, a picture is only smooth if every pixel of it counts.
                let how = D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC;
                let _ = c.rt.cast::<ID2D1DeviceContext>().map(|d| unsafe { d.DrawBitmap(b, Some(&r.d2d()), 1.0, how, None, None) });
            }
        };
        let logo = || bitmap((64, 64, logo(64)));
        let (dark, white, soft) = (fade(rgb(0x14151b), 0.96), rgb(0xf5f5f8), rgb(0xa9acb8));
        // A clip that was saved gets a tick, a warning its triangle, a recording its dot.
        let sign = |r: Rect, size: f32, ink: Color| match self.title {
            SAVED => c.icon(r, '\u{e73e}', size, ink),
            MISSING => c.icon(r, '\u{e7ba}', size, ink),
            _ => c.circle(r.x + r.w / 2.0, r.y + r.h / 2.0, size * 0.36, if self.title == STARTED { rgb(0xe5484d) } else { ink }),
        };
        c.words.set(true);
        let (w, h) = LOOKS[self.look.min(LOOKS.len() - 1)].1;
        let mut r = Rect::new(0.0, 0.0, w, h);
        match self.look {
            0 => {
                let warning = self.title == MISSING;
                let cup = if warning { None } else { cup() };
                c.shade(r, 3.0, rgb(0xf4f5f8), rgb(0xd6d8df));
                r = r.pad(8.0, 8.0);
                let badge = r.left(60.0);
                c.fill(badge, 2.0, rgb(0x0c0d12));
                picture(badge.pad(3.0, 3.0), &cup);
                if warning {
                    sign(badge, 30.0, rgb(0xffb547));
                }
                r.left(14.0);
                picture(r.right(48.0).middle(40.0, 40.0), &logo());
                let mut line = r.pad(0.0, 3.0);
                c.text(line.top(30.0), self.title, font(20.0), Side::Left, rgb(0x15161b));
                if !warning {
                    picture(line.left(22.0).middle(22.0, 22.0), &cup);
                    line.left(6.0);
                }
                c.text(line, &self.what, font(15.0), Side::Left, rgb(0x2b2d36));
            }
            1 => {
                c.fill(r, h / 2.0, dark);
                c.frame(r, h / 2.0, 1.5, fade(self.accent, 0.55));
                let mut r = r.pad(8.0, 8.0);
                let round = r.left(r.h);
                c.circle(round.x + round.w / 2.0, round.y + round.h / 2.0, round.w / 2.0, self.accent);
                sign(round, 24.0, rgb(0x17130c));
                r.left(14.0);
                r.right(14.0);
                c.text(r.top(29.0), self.title, font(18.0).heavy(), Side::Left, white);
                c.text(r, &self.what, font(14.0), Side::Left, soft);
            }
            2 => {
                c.fill(r, 16.0, dark);
                c.frame(r, 16.0, 1.0, fade(white, 0.14));
                let mut r = r.pad(14.0, 13.0);
                picture(r.left(56.0).middle(48.0, 48.0), &logo());
                r.left(12.0);
                sign(r.right(26.0), 20.0, self.accent);
                c.text(r.top(31.0), self.title, font(18.0).heavy(), Side::Left, white);
                c.text(r, &self.what, font(14.0), Side::Left, soft);
            }
            3 => {
                c.fill(r, 6.0, dark);
                c.round_clip(r, 6.0);
                c.fill(r.left(5.0), 0.0, self.accent);
                c.unround();
                r.left(10.0);
                sign(r.left(22.0), 16.0, self.accent);
                r.left(8.0);
                r.right(12.0);
                let f = font(15.5).heavy();
                c.text(r.left(c.width(self.title, f) + 2.0), self.title, f, Side::Left, white);
                r.left(12.0);
                c.text(r, &self.what, font(13.5), Side::Left, soft);
            }
            _ => {
                c.fill(r, h / 2.0, dark);
                let f = font(14.5).bold();
                let words = c.width(self.title, f);
                let mut line = r.middle((words + 26.0).min(r.w - 20.0), r.h);
                sign(line.left(18.0), 14.0, self.accent);
                line.left(8.0);
                c.text(line, self.title, f, Side::Left, white);
            }
        }
    }

    /// Its picture: width, height and BGRA.
    pub fn picture(&self, scale: f32) -> Result<Pixels> {
        let (w, h) = LOOKS[self.look].1;
        let (w, h) = ((w * scale) as u32, (h * scale) as u32);
        Ok((w, h, offscreen(w, h, scale, |c| self.draw(c), |_, p| p.to_vec())?))
    }
}

fn run(note: &Note, (_, side, top): (&str, i32, bool), turn: u32) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: w!("recorder-note"), ..Default::default() };
        RegisterClassW(&class);
        let scale = GetDpiForSystem() as f32 / 96.0;
        let (w, h) = LOOKS[note.look].1;
        let size = SIZE { cx: (w * scale) as i32, cy: (h * scale) as i32 };
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let x = (GetSystemMetrics(SM_CXSCREEN) - size.cx) * (side + 1) / 2 - GAP * side;
        // Above the taskbar, if there is one.
        let mut free = RECT { bottom: GetSystemMetrics(SM_CYSCREEN), ..Default::default() };
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut free as *mut _ as *mut _), Default::default());
        let y = if top { GAP } else { free.bottom - size.cy - GAP };
        let hwnd = CreateWindowExW(style, class.lpszClassName, None, WS_POPUP, x, y, size.cx, size.cy, None, None, Some(instance), None)?;
        THERE.store(hwnd.0 as isize, SeqCst);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let done = offscreen(
            size.cx as u32,
            size.cy as u32,
            scale,
            |c| note.draw(c),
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
                    // It comes from the nearest edge.
                    let far = ((1.0 - there) * 60.0 * scale) as i32;
                    let at = POINT { x: x + far * side, y: if side != 0 { y } else { y + if top { -far } else { far } } };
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
