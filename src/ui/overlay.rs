//! A thin strip at the edge of the main screen: whether the microphone hears the user, and a light per
//! screen for what is kept and recorded. Clicks go through it and recordings do not show it.
// shortcut: games in exclusive full screen hide it, as they hide every window; only code inside the
// game could change that, which anti-cheat programs forbid.
use crate::App;
use crate::record::audio;
use crate::ui::gfx::*;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const GREEN: Color = rgb(0x3ddc84);
const RED: Color = rgb(0xf2555a);
/// Narrow enough to stay beside the close button of a maximised window.
const W: f32 = 14.0;
/// From one screen's light to the next.
const STEP: f32 = 8.0;
const GAP: i32 = 2;

#[derive(Clone, PartialEq)]
struct Shown {
    corner: u32,
    accent: u32,
    level: u32,
    mic: bool,
    screens: Vec<Light>,
}

/// What to show, and whether a thread is showing it.
static STATE: Mutex<(Option<Shown>, bool)> = Mutex::new((None, false));

/// 0 is silence and 1 full strength, spread as people hear it. 50 dB below full strength is silence.
pub fn loudness(peak: f32) -> f32 {
    (1.0 + 20.0 * peak.max(1e-6).log10() / 50.0).clamp(0.0, 1.0)
}

/// Follows the program's state and settings.
pub fn show(app: &App) {
    let c = &app.cfg;
    let screens = app.captures.iter().enumerate().map(|(i, s)| match s {
        Some(s) if s.recording.is_some() => Light::Recording,
        Some(_) if app.keeps(i) => Light::Kept,
        _ => Light::Off,
    });
    let mut state = STATE.lock().unwrap();
    state.0 = c.overlay.then(|| Shown {
        corner: c.corner,
        accent: crate::ui::ACCENTS[c.accent as usize],
        level: c.voice_level,
        mic: c.mic,
        screens: screens.collect(),
    });
    if state.0.is_some() && !state.1 {
        state.1 = true;
        std::thread::spawn(|| {
            if let Err(e) = run() {
                crate::log(&format!("overlay: {e}"));
                STATE.lock().unwrap().1 = false;
            }
        });
    }
}

/// What the strip looks like; it is only drawn again when this changes.
#[derive(Clone, PartialEq)]
struct Face {
    corner: u32,
    accent: u32,
    /// Nothing listens to the microphone, it is quiet, or it hears the user.
    mic: Option<bool>,
    screens: Vec<Light>,
}

#[derive(Clone, Copy, PartialEq)]
enum Light {
    Off,
    Kept,
    Recording,
}

fn face(s: Shown, spoke: &mut Instant) -> Face {
    let mic = audio::voice().filter(|_| s.mic).map(|peak| {
        if peak > 0.0 && loudness(peak) * 100.0 >= s.level as f32 {
            *spoke = Instant::now();
        }
        // Between two words it should not flicker.
        spoke.elapsed() < Duration::from_millis(350)
    });
    Face { corner: s.corner, accent: s.accent, mic, screens: s.screens }
}

impl Face {
    fn height(&self) -> f32 {
        W + 3.0 + self.screens.len() as f32 * STEP
    }

    fn draw(&self, c: &Canvas) {
        let r = Rect::new(0.0, 0.0, W, self.height());
        c.fill(r, W / 2.0, fade(rgb(0x101116), 0.5));
        let (color, middle) = (if self.mic == Some(true) { GREEN } else { fade(rgb(0xffffff), 0.7) }, W / 2.0);
        // The icon font is not readable this small.
        c.fill(Rect::new(5.0, 2.0, 4.0, 7.0), 2.0, color);
        c.clip(Rect::new(0.0, 7.0, W, 6.0));
        c.frame(Rect::new(3.0, 3.0, 8.0, 8.0), 4.0, 1.0, color);
        c.unclip();
        c.fill(Rect::new(6.0, 11.0, 2.0, 2.0), 0.0, color);
        if self.mic.is_none() {
            c.line(2.5, 3.0, W - 2.5, 12.0, 1.5, RED);
        }
        for (i, light) in self.screens.iter().enumerate() {
            let y = W + 1.0 + (i as f32 + 0.5) * STEP;
            match light {
                Light::Off => c.circle(middle, y, 1.5, fade(rgb(0xffffff), 0.4)),
                Light::Kept => c.circle(middle, y, 2.0, rgb(self.accent)),
                Light::Recording => c.circle(middle, y, 3.0, RED),
            }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn run() -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class =
            WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: w!("recorder-overlay"), ..Default::default() };
        RegisterClassW(&class);
        let scale = GetDpiForSystem() as f32 / 96.0;
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let hwnd = CreateWindowExW(style, class.lpszClassName, None, WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None)?;
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let mut old: Option<Face> = None;
        let mut spoke = Instant::now() - Duration::from_secs(1);
        let mut turn = 0u32;
        let done = loop {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            let now = {
                let mut state = STATE.lock().unwrap();
                if state.0.is_none() {
                    state.1 = false;
                    break Ok(());
                }
                state.0.clone().unwrap()
            };
            let new = face(now, &mut spoke);
            if old.as_ref() != Some(&new) {
                let size = SIZE { cx: (W * scale).ceil() as i32, cy: (new.height() * scale).ceil() as i32 };
                let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
                let at = POINT {
                    x: if new.corner % 2 == 0 { w - size.cx - GAP } else { GAP },
                    y: if new.corner < 2 { GAP } else { h - size.cy - GAP },
                };
                let shown = offscreen(
                    size.cx as u32,
                    size.cy as u32,
                    scale,
                    |c| new.draw(c),
                    |dc, _| {
                        let how = BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            SourceConstantAlpha: 255,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                            ..Default::default()
                        };
                        let from = POINT::default();
                        UpdateLayeredWindow(hwnd, None, Some(&at), Some(&size), Some(dc), Some(&from), COLORREF(0), Some(&how), ULW_ALPHA)
                    },
                );
                if let Err(e) = shown.and_then(|r| r) {
                    break Err(e);
                }
                if old.is_none() {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
                old = Some(new);
            }
            // Games that open later put themselves on top.
            turn += 1;
            if turn.is_multiple_of(20) {
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            // Unlike sleeping, this answers whoever asks the window something.
            MsgWaitForMultipleObjects(None, false, 90, QS_ALLINPUT);
        };
        let _ = DestroyWindow(hwnd);
        done
    }
}
