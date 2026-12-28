//! Finds where programs that must not be seen show up on the screens. Nothing is changed in those
//! programs, so games and their guards never notice: the places are covered in the recorded picture.
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

/// (left, top, right, bottom), in pixels of the desktop.
pub type Box4 = [i32; 4];

/// How long a place stays covered after the window has left it. Windows lets windows fade out, and
/// a picture may be a little older than what is known about the windows.
const LINGER: Duration = Duration::from_millis(450);

struct Window {
    handle: isize,
    area: Box4,
    secret: bool,
    /// Nothing behind it can be seen.
    solid: bool,
}

/// Whose window it is.
#[derive(Clone, Copy, PartialEq)]
enum Owner {
    Secret,
    /// Its small pictures of windows would give them away.
    Shell,
    /// Shows the messages that programs send.
    Messages,
    Other,
}

pub struct Watcher {
    list: Vec<String>,
    /// The owners of windows by process, and when that was found out.
    known: HashMap<u32, (Owner, Instant)>,
    /// Where each secret window was lately.
    trail: HashMap<isize, Vec<(Instant, Box4)>>,
    covers: Vec<(Instant, Vec<Box4>)>,
}

/// What is left of `a` without `b`.
fn cut(a: Box4, b: Box4) -> Vec<Box4> {
    let m = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    if m[0] >= m[2] || m[1] >= m[3] {
        return vec![a];
    }
    [[a[0], a[1], a[2], m[1]], [a[0], m[3], a[2], a[3]], [a[0], m[1], m[0], m[3]], [m[2], m[1], a[2], m[3]]]
        .into_iter()
        .filter(|r| r[0] < r[2] && r[1] < r[3])
        .collect()
}

/// The parts of secret windows that can be seen. `windows` begins with the one in front.
fn visible(windows: &[Window]) -> Vec<Box4> {
    let mut out = Vec::new();
    for (i, w) in windows.iter().enumerate().filter(|w| w.1.secret) {
        let mut left = vec![w.area];
        for above in windows[..i].iter().filter(|a| a.solid && !a.secret) {
            left = left.into_iter().flat_map(|r| cut(r, above.area)).collect();
        }
        out.extend(left);
    }
    out
}

/// Everywhere a window can have been that was seen at these places. Between two looks it may have
/// turned around farther out, by no more than it moves from one look to the next.
fn reach(trail: &[Box4]) -> Box4 {
    let step = trail.windows(2).flat_map(|w| (0..4).map(|i| (w[1][i] - w[0][i]).abs())).max().unwrap_or(0).min(400);
    let all = trail.iter().fold(trail[0], |a, t| [a[0].min(t[0]), a[1].min(t[1]), a[2].max(t[2]), a[3].max(t[3])]);
    [all[0] - step, all[1] - step, all[2] + step, all[3] + step]
}

fn class(h: HWND) -> String {
    let mut name = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..n])
}

fn process(h: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

unsafe extern "system" fn add(h: HWND, out: LPARAM) -> BOOL {
    unsafe { (*(out.0 as *mut Vec<HWND>)).push(h) };
    true.into()
}

impl Watcher {
    pub fn new(list: &[String]) -> Watcher {
        Watcher { list: list.to_vec(), known: HashMap::new(), trail: HashMap::new(), covers: vec![] }
    }

    fn owner(&mut self, pid: u32) -> Owner {
        // Windows gives the numbers of closed programs to new ones.
        if let Some((owner, since)) = self.known.get(&pid)
            && since.elapsed() < Duration::from_secs(3)
        {
            return *owner;
        }
        let all = crate::record::audio::processes();
        let find = |pid| all.iter().find(|p| p.0 == pid);
        // Many programs show their pages through this helper of Windows.
        let helper = |p: &&(u32, u32, String)| p.2.eq_ignore_ascii_case("msedgewebview2.exe");
        let mut p = find(pid);
        for _ in 0..4 {
            p = p.filter(helper).and_then(|h| find(h.1)).or(p);
        }
        let owner = match p.map_or("", |p| &p.2) {
            n if self.list.iter().any(|l| l.eq_ignore_ascii_case(n)) => Owner::Secret,
            n if n.eq_ignore_ascii_case("explorer.exe") => Owner::Shell,
            n if n.eq_ignore_ascii_case("ShellExperienceHost.exe") => Owner::Messages,
            _ => Owner::Other,
        };
        self.known.insert(pid, (owner, Instant::now()));
        owner
    }

    /// The program behind a window; store apps live inside a window that belongs to Windows.
    fn behind(&mut self, h: HWND, class: &str) -> Owner {
        let owner = self.owner(process(h));
        if class != "ApplicationFrameWindow" || owner == Owner::Secret {
            return owner;
        }
        let mut inside: Vec<HWND> = Vec::new();
        let _ = unsafe { EnumChildWindows(Some(h), Some(add), LPARAM(&mut inside as *mut _ as isize)) };
        if inside.into_iter().any(|c| self.owner(process(c)) == Owner::Secret) { Owner::Secret } else { owner }
    }

    /// Where a secret window can be, considering where it was a moment ago.
    fn follow(&mut self, h: HWND, area: Box4, now: Instant) -> Box4 {
        let trail = self.trail.entry(h.0 as isize).or_default();
        while trail.len() > 1 && trail[1].0 + LINGER < now {
            trail.remove(0);
        }
        if trail.last().is_none_or(|t| t.1 != area) {
            trail.push((now, area));
        }
        reach(&trail.iter().map(|t| t.1).collect::<Vec<_>>())
    }

    /// What has to be covered right now. Ask after the picture was taken, not before.
    pub fn look(&mut self) -> Vec<Box4> {
        let now = Instant::now();
        let mut all: Vec<HWND> = Vec::new();
        let _ = unsafe { EnumWindows(Some(add), LPARAM(&mut all as *mut _ as isize)) };
        let (mut windows, mut thumbs, mut messages, mut open) = (Vec::new(), Vec::new(), Vec::new(), false);
        for h in all {
            if !unsafe { IsWindowVisible(h) }.as_bool() {
                continue;
            }
            let class = class(h);
            let owner = self.behind(h, &class);
            // Minimised windows still have pictures in the taskbar.
            open |= owner == Owner::Secret;
            let Some((area, solid)) = place(h, &class, owner == Owner::Secret) else { continue };
            match owner {
                Owner::Shell if !solid && !HARMLESS.contains(&class.as_str()) => thumbs.push(area),
                Owner::Messages => messages.push(area),
                _ => {}
            }
            let area = if owner == Owner::Secret { self.follow(h, area, now) } else { area };
            windows.push(Window { handle: h.0 as isize, area, secret: owner == Owner::Secret, solid });
        }
        self.trail.retain(|h, _| windows.iter().any(|w| w.handle == *h));
        let mut covers = visible(&windows);
        covers.extend(messages);
        if open {
            covers.extend(thumbs);
        }
        covers.sort();
        if self.covers.last().is_none_or(|c| c.1 != covers) {
            self.covers.push((now, covers));
        }
        // An old state counts until the next one has been there for long enough.
        while self.covers.len() > 1 && self.covers[1].0 + LINGER < now {
            self.covers.remove(0);
        }
        let mut out: Vec<Box4> = self.covers.iter().flat_map(|c| &c.1).copied().collect();
        out.sort();
        out.dedup();
        out
    }
}

/// Windows of the shell that show nothing of other programs.
const HARMLESS: [&str; 8] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "CabinetWClass",
    "#32770",
    "EdgeUiInputTopWndClass",
    "ThumbnailDeviceHelperWnd",
];

/// Where a window is on the screens, if it is there at all, and whether it hides what is behind it.
/// In doubt it does not. Secret windows get their full size, others only what is surely solid.
fn place(h: HWND, class: &str, secret: bool) -> Option<(Box4, bool)> {
    unsafe {
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
        if IsIconic(h).as_bool() || cloaked != 0 {
            return None;
        }
        let (mut r, mut f) = (RECT::default(), RECT::default());
        GetWindowRect(h, &mut r).ok()?;
        let whole = [r.left, r.top, r.right, r.bottom];
        if r.left >= r.right || r.top >= r.bottom {
            return None;
        }
        // Without the invisible borders that a window is resized by.
        let _ = DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut f as *mut _ as _, 16);
        let frame = if f.left < f.right { [f.left, f.top, f.right, f.bottom] } else { whole };
        if secret {
            // One pixel more, for the thin line around it.
            return Some(([frame[0] - 1, frame[1] - 1, frame[2] + 1, frame[3] + 1], false));
        }
        let ex = WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32);
        let titled = WINDOW_STYLE(GetWindowLongW(h, GWL_STYLE) as u32).contains(WS_CAPTION);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut info);
        let m = info.rcMonitor;
        let full = r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom;
        let glass = ex.contains(WS_EX_LAYERED)
            || ex.contains(WS_EX_TRANSPARENT)
            || ["Windows.UI.", "Xaml", "Shell_", "CASCADIA_"].iter().any(|c| class.starts_with(c))
            // Browsers draw like this too, but overlays have no title and stay on top.
            || ex.contains(WS_EX_NOREDIRECTIONBITMAP) && !titled && (!full || ex.contains(WS_EX_TOPMOST));
        if glass {
            return Some((whole, false));
        }
        // Round corners show what is behind them.
        let round = if full || IsZoomed(h).as_bool() { 0 } else { 12 };
        let inner = [frame[0] + round, frame[1] + round, frame[2] - round, frame[3] - round];
        Some((inner, inner[0] < inner[2] && inner[1] < inner[3]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_can_be_seen_is_covered() {
        let w = |area, secret, solid| Window { handle: 0, area, secret, solid };
        let secret = [0, 0, 100, 100];
        // A game in front of it hides it by itself; a see-through window does not.
        assert!(visible(&[w([-5, -5, 200, 200], false, true), w(secret, true, false)]).is_empty());
        assert_eq!(visible(&[w([-5, -5, 200, 200], false, false), w(secret, true, false)]), [secret]);
        assert_eq!(visible(&[w(secret, true, false), w([0, 0, 50, 50], false, true)]), [secret]);
        // Half covered: exactly the other half is left.
        let left = visible(&[w([50, 20, 300, 60], false, true), w(secret, true, false)]);
        let size = |r: &Box4| (r[2] - r[0]) * (r[3] - r[1]);
        assert_eq!(left.iter().map(size).sum::<i32>(), 100 * 100 - 50 * 40);
        assert_eq!(reach(&[secret]), secret);
        assert_eq!(reach(&[secret, [30, 0, 130, 100]]), [-30, -30, 160, 130]);
        assert!(left.iter().all(|r| cut(*r, [50, 20, 100, 60]) == [*r]));
    }
}
