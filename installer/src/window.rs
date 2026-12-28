//! The installer's window: one page that asks, shows progress and says how it went.
use crate::gfx::*;
use crate::lang::{self, tr};
use crate::steps::{self, Plan, Res};
use std::cell::RefCell;
use std::path::PathBuf;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Progress of the work, in thousandths.
const WM_PROGRESS: u32 = WM_APP;
/// The work ended; lparam is a boxed `Res<()>`.
const WM_DONE: u32 = WM_APP + 1;
const SIZE: (f32, f32) = (600.0, 604.0);

const BG: Color = rgb(0x15141b);
const PANEL: Color = rgb(0x1f1d28);
const RAISED: Color = rgb(0x2c2a39);
const LINE: Color = rgb(0x3a3748);
const TEXT: Color = rgb(0xf4f2f8);
const MUTED: Color = rgb(0xaaa5ba);
const ACCENT: Color = rgb(0xffb547);
const INK: Color = rgb(0x1a1420);
const RED: Color = rgb(0xd93a4e);

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Program,
    Clips,
    Autostart,
    Desktop,
    Language,
    Go,
    Launch,
    Close,
}

enum Stage {
    Ask,
    Working(f32),
    Done,
    Failed(String),
}

struct Window {
    s: Surface,
    plan: Plan,
    remove: bool,
    stage: Stage,
    mouse: (f32, f32),
    /// What can be clicked in the last picture.
    acts: Vec<(Act, Rect)>,
    /// What the keyboard is on, once it was used.
    focus: Option<usize>,
}

thread_local!(static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) });

fn with<T>(f: impl FnOnce(&mut Window) -> T) -> Option<T> {
    WINDOW.with(|w| w.try_borrow_mut().ok()?.as_mut().map(f))
}

impl Window {
    fn button(&mut self, act: Act, r: Rect, text: &str, back: Color, ink: Color) {
        let over = r.has(self.mouse.0, self.mouse.1);
        let f = if r.h > 46.0 { font(16.5).heavy() } else { font(14.0).bold() };
        self.s.canvas.fill(r, 10.0, blend(back, rgb(0xffffff), if over { 0.12 } else { 0.0 }));
        self.s.canvas.text(r, text, f, Side::Center, ink);
        self.can(act, r);
    }

    fn can(&mut self, act: Act, r: Rect) {
        if self.focus == Some(self.acts.len()) {
            self.s.canvas.frame(r.pad(-3.0, -3.0), 12.0, 2.0, TEXT);
        }
        self.acts.push((act, r));
    }

    fn place(&mut self, act: Act, mut r: Rect, name: &str, path: String) {
        self.s.canvas.fill(r, 12.0, PANEL);
        r = r.pad(18.0, 12.0);
        let b = r.left(76.0).middle(76.0, 36.0);
        self.button(act, b, "غيّر", RAISED, TEXT);
        r.left(14.0);
        self.s.canvas.text(r.top(22.0), name, font(14.5).bold(), Side::Right, TEXT);
        self.s.canvas.text(r.top(22.0), &path, font(13.0), Side::Right, MUTED);
    }

    fn switch(&mut self, act: Act, r: Rect, name: &str, on: bool) {
        self.s.canvas.fill(r, 12.0, PANEL);
        let mut inner = r.pad(18.0, 0.0);
        let t = inner.left(76.0).middle(46.0, 26.0);
        self.s.canvas.fill(t, 13.0, if on { ACCENT } else { LINE });
        self.s.canvas.circle(if on { t.x + 13.0 } else { t.end() - 13.0 }, t.y + 13.0, 9.0, if on { INK } else { TEXT });
        self.s.canvas.text(inner, name, font(14.5).bold(), Side::Right, TEXT);
        self.can(act, r);
    }

    fn draw(&mut self) {
        self.acts.clear();
        self.s.canvas.words.set(true);
        self.s.begin(BG);
        let mut r = self.s.size().pad(32.0, 28.0);
        if matches!(self.stage, Stage::Ask) && !self.remove {
            // In the other language, for whoever cannot read this one.
            let b = Rect { h: 34.0, ..r }.left(92.0);
            self.button(Act::Language, b, if self.plan.english { "العربية" } else { "English" }, PANEL, TEXT);
        }
        let big = |w: &mut Window, r: &mut Rect, act, text: &str, back, ink| {
            let b = r.bottom(52.0);
            w.button(act, b, text, back, ink);
        };
        let title = if self.remove { "إزالة المسجل" } else { "تثبيت المسجل" };
        let mut head = r.top(38.0);
        head.left(100.0);
        self.s.canvas.text(head, title, font(26.0).heavy(), Side::Right, TEXT);
        let about =
            if self.remove { "" } else { "يحفظ آخر الدقايق من لعبك، ويسجل كل شاشة بملف لحالها." };
        self.s.canvas.text(r.top(28.0), about, font(14.5), Side::Right, MUTED);
        r.top(20.0);
        let note = |w: &Window, r: Rect, text: &str, c| w.s.canvas.text(r, text, font(14.5).wrap(), Side::Right, c);
        match &self.stage {
            Stage::Ask if self.remove => {
                note(self, r, "ينحذف البرنامج وإعداداته، والتعديلات اللي ما صدّرتها من المحرر. مقاطعك وتسجيلاتك تبقى مكانها.", TEXT);
                big(self, &mut r, Act::Go, "احذف المسجل", RED, rgb(0xffffff));
            }
            Stage::Ask => {
                let (program, clips) = (self.plan.program.display().to_string(), self.plan.clips.display().to_string());
                self.place(Act::Program, r.top(70.0), "مكان البرنامج", program);
                r.top(12.0);
                self.place(Act::Clips, r.top(70.0), "مكان المقاطع", clips);
                r.top(12.0);
                self.switch(Act::Autostart, r.top(52.0), "يشتغل لحاله أول ما يشتغل الجهاز", self.plan.autostart);
                r.top(12.0);
                self.switch(Act::Desktop, r.top(52.0), "أيقونة على سطح المكتب", self.plan.desktop);
                r.top(16.0);
                note(
                    self,
                    r,
                    "أول ما يشتغل يبدأ يحفظ آخر 5 دقايق من شاشاتك وصوت الجهاز والمايك. كل هذا على جهازك، وتقدر تغيّره من الإعدادات.",
                    MUTED,
                );
                big(self, &mut r, Act::Go, "ثبّت", ACCENT, INK);
            }
            Stage::Working(done) => {
                let done = *done;
                note(self, r.top(40.0), if self.remove { "ينحذف..." } else { "يتثبت..." }, TEXT);
                let bar = r.top(10.0);
                self.s.canvas.fill(bar, 5.0, RAISED);
                self.s.canvas.fill(Rect { x: bar.end() - bar.w * done, w: bar.w * done, ..bar }, 5.0, ACCENT);
            }
            Stage::Done => {
                let text = if self.remove {
                    "انحذف المسجل. مقاطعك باقية مكانها."
                } else {
                    "تثبّت. تلقاه في قائمة ابدأ باسم \"المسجل\"، وأيقونته تصير جنب الساعة وهو شغال."
                };
                note(self, r, text, TEXT);
                big(self, &mut r, Act::Close, "سكّر", RAISED, TEXT);
                if !self.remove {
                    r.bottom(12.0);
                    big(self, &mut r, Act::Launch, "شغّل المسجل", ACCENT, INK);
                }
            }
            Stage::Failed(e) => {
                let text = say!("ما كمل: {e}", "It did not finish: {e}");
                note(self, r, &text, TEXT);
                big(self, &mut r, Act::Go, "حاول مرة ثانية", ACCENT, INK);
            }
        }
        // After losing the graphics card the next picture may work again.
        if self.s.show().is_err() {
            let _ = self.s.resize(self.s.scale);
        }
    }
}

fn pick(hwnd: HWND) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        d.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        d.Show(Some(hwnd)).ok()?;
        let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        path.map(PathBuf::from)
    }
}

fn act(hwnd: HWND, act: Act) {
    match act {
        Act::Program => {
            if let Some(p) = pick(hwnd) {
                // A folder of its own, so the files do not mix with others.
                with(|w| w.plan.program = if p.ends_with("Recorder") { p } else { p.join("Recorder") });
            }
        }
        Act::Clips => {
            if let Some(p) = pick(hwnd) {
                with(|w| w.plan.clips = p);
            }
        }
        Act::Autostart => _ = with(|w| w.plan.autostart ^= true),
        Act::Desktop => _ = with(|w| w.plan.desktop ^= true),
        Act::Language => {
            let english = with(|w| {
                w.plan.english ^= true;
                w.plan.english
            });
            lang::set(english == Some(true));
            let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(tr("تثبيت المسجل"))) };
        }
        Act::Go => {
            let Some((plan, remove)) = with(|w| {
                w.stage = Stage::Working(0.0);
                (Plan { program: w.plan.program.clone(), clips: w.plan.clips.clone(), ..w.plan }, w.remove)
            }) else {
                return;
            };
            let window = hwnd.0 as isize;
            std::thread::spawn(move || {
                let post = |msg, l: isize| _ = unsafe { PostMessageW(Some(HWND(window as _)), msg, WPARAM(0), LPARAM(l)) };
                let done = if remove { steps::uninstall() } else { steps::install(&plan, |p| post(WM_PROGRESS, (p * 1000.0) as isize)) };
                post(WM_DONE, Box::into_raw(Box::new(done)) as isize);
            });
        }
        Act::Launch => {
            with(|w| steps::launch(&w.plan.program));
            unsafe { _ = DestroyWindow(hwnd) };
        }
        Act::Close => unsafe { _ = DestroyWindow(hwnd) },
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let redraw = || _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    unsafe {
        match msg {
            WM_PAINT => {
                let mut p = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut p);
                with(Window::draw);
                let _ = EndPaint(hwnd, &p);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEMOVE | WM_LBUTTONUP => {
                let hit = with(|u| {
                    let x = (l.0 & 0xffff) as i16 as f32 / u.s.scale;
                    u.mouse = (x, (l.0 >> 16 & 0xffff) as i16 as f32 / u.s.scale);
                    u.acts.iter().find(|a| a.1.has(u.mouse.0, u.mouse.1)).map(|a| a.0)
                });
                SetCursor(LoadCursorW(None, if matches!(hit, Some(Some(_))) { IDC_HAND } else { IDC_ARROW }).ok());
                if let (WM_LBUTTONUP, Some(Some(a))) = (msg, hit) {
                    with(|u| u.focus = None);
                    act(hwnd, a);
                }
                redraw();
            }
            WM_KEYDOWN => {
                let key = VIRTUAL_KEY(w.0 as u16);
                let chosen = with(|u| {
                    let count = u.acts.len().max(1);
                    let back = GetKeyState(VK_SHIFT.0 as i32) < 0;
                    if key == VK_TAB {
                        u.focus =
                            Some(u.focus.map_or(if back { count - 1 } else { 0 }, |f| (f + if back { count - 1 } else { 1 }) % count));
                    }
                    u.focus.and_then(|f| u.acts.get(f)).filter(|_| key == VK_RETURN || key == VK_SPACE).map(|a| a.0)
                });
                if let Some(Some(a)) = chosen {
                    act(hwnd, a);
                }
                redraw();
            }
            WM_PROGRESS => {
                with(|u| u.stage = Stage::Working(l.0 as f32 / 1000.0));
                redraw();
            }
            WM_DONE => {
                let done = *Box::from_raw(l.0 as *mut Res<()>);
                with(|u| {
                    u.focus = None;
                    u.stage = done.map_or_else(Stage::Failed, |_| Stage::Done);
                });
                redraw();
            }
            // Half an installation helps nobody.
            WM_CLOSE if with(|u| matches!(u.stage, Stage::Working(_))) == Some(true) => {}
            WM_DPICHANGED => {
                let r = *(l.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                with(|u| u.s.resize((w.0 & 0xffff) as f32 / 96.0));
                redraw();
            }
            WM_DESTROY => {
                if with(|u| u.remove && matches!(u.stage, Stage::Done)) == Some(true) {
                    steps::vanish();
                }
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
    }
    LRESULT(0)
}

pub fn run(plan: Plan, remove: bool) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: w!("recorder-setup"),
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&class);
        let dpi = GetDpiForSystem();
        let scale = dpi as f32 / 96.0;
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut r = RECT { left: 0, top: 0, right: (SIZE.0 * scale) as i32, bottom: (SIZE.1 * scale) as i32 };
        AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi)?;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - h) / 2);
        let title = &HSTRING::from(tr(if remove { "إزالة المسجل" } else { "تثبيت المسجل" }));
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("recorder-setup"), title, style, x, y, w, h, None, None, Some(instance), None)?;
        let (dark, back) = (BOOL(1), 0x1b1415u32);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &back as *const _ as _, 4);
        let s = Surface::new(hwnd, GetDpiForWindow(hwnd) as f32 / 96.0)?;
        let window = Window { s, plan, remove, stage: Stage::Ask, mouse: (-1.0, -1.0), acts: vec![], focus: None };
        WINDOW.with(|u| *u.borrow_mut() = Some(window));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
        Ok(())
    }
}
