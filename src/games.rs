//! Which game fills which screen, so that a clip can carry its name. It only looks at windows from
//! outside, as the taskbar does.
use crate::config::Route;
use crate::record::audio::{now, processes};
use crate::record::screens::screens;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Parts of Windows and tools that fill the screen for a moment.
const TOOLS: [&str; 6] =
    ["explorer.exe", "LockApp.exe", "SearchHost.exe", "SnippingTool.exe", "ScreenClippingHost.exe", "NVIDIA Overlay.exe"];

#[derive(Default)]
pub struct Games {
    /// The last window looked at, its process and its program.
    last: (isize, u32, String),
    /// For each screen the latest game on it, and when it was there.
    seen: Vec<Option<(String, i64)>>,
}

impl Games {
    /// Remembers the game in front, if there is one.
    pub fn look(&mut self, route: &Route, listed: &[String]) {
        unsafe {
            let (window, mut pid, mut r) = (GetForegroundWindow(), 0, RECT::default());
            GetWindowThreadProcessId(window, Some(&mut pid));
            if pid == 0 || pid == std::process::id() || GetWindowRect(window, &mut r).is_err() {
                return;
            }
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            let m = info.rcMonitor;
            // A maximised window can cover its screen too, but it has a title bar.
            let bar = GetWindowLongW(window, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
            // Those that lie over a game are see-through or have no place in the taskbar.
            let over = GetWindowLongW(window, GWL_EXSTYLE) as u32 & (WS_EX_LAYERED.0 | WS_EX_TOOLWINDOW.0) != 0;
            let full = !bar && !over && r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom;
            if !full && listed.is_empty() {
                return;
            }
            if (self.last.0, self.last.1) != (window.0 as isize, pid) {
                let exe = processes().into_iter().find(|p| p.0 == pid).map(|p| p.2).unwrap_or_default();
                self.last = (window.0 as isize, pid, exe);
            }
            let exe = &self.last.2;
            let known = listed.iter().any(|g| g.eq_ignore_ascii_case(exe));
            // Browsers, players and calls have their own sound groups and fill the screen as well.
            let maybe = full && !exe.is_empty() && !TOOLS.iter().any(|t| t.eq_ignore_ascii_case(exe)) && route.group(exe) == Some(0);
            if !known && !maybe {
                return;
            }
            let mut title = [0u16; 200];
            let n = GetWindowTextW(window, &mut title) as usize;
            let name = name(&String::from_utf16_lossy(&title[..n]), exe);
            if let Some(i) = screens().iter().position(|s| s.monitor == monitor.0 as isize) {
                self.seen.resize(self.seen.len().max(i + 1), None);
                if self.on(i, 60) != Some(&name) {
                    crate::log(&format!("{name} ({exe}) is in front on screen {}, filling it: {full}", i + 1));
                }
                self.seen[i] = Some((name, now()));
            }
        }
    }

    /// The game that was on this screen during the last `seconds`.
    pub fn on(&self, screen: usize, seconds: u32) -> Option<&str> {
        let (name, at) = self.seen.get(screen)?.as_ref()?;
        (now() - at <= seconds as i64 * 10_000_000).then_some(name)
    }
}

/// Tells the player about a game whose picture cannot be captured. While it fills the screen nothing
/// can be shown over it, so there is a sound first, and the words come once it is out of the way.
#[derive(Default)]
pub struct Missing {
    /// How many looks in a row found it.
    looks: u32,
    /// The process that was told about already.
    told: u32,
    owed: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Tell {
    Sound(String),
    Words(String),
}

impl Missing {
    /// `game` is the process and the name of what has a recorded screen to itself now.
    pub fn look(&mut self, game: Option<(u32, String)>) -> Option<Tell> {
        let Some((pid, name)) = game else {
            self.looks = 0;
            return self.owed.take().map(Tell::Words);
        };
        self.looks += 1;
        // Some games only pass through this mode as they start.
        if self.looks != 2 || pid == self.told {
            return None;
        }
        self.told = pid;
        self.owed = Some(name.clone());
        Some(Tell::Sound(name))
    }
}

/// A game's name as it can stand in a file name. It has no `_`, which ends it there.
fn name(title: &str, exe: &str) -> String {
    let clean = |t: &str| {
        let t: String = t
            .chars()
            .filter(|c| !"™®©".contains(*c))
            .map(|c| if c.is_control() || r#"\/:*?"<>|_"#.contains(c) { ' ' } else { c })
            .collect();
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        t.chars().take(40).collect::<String>().trim_matches([' ', '.']).to_string()
    };
    // What comes after the dash changes while playing: a level, a server.
    let title = clean(title.split(" - ").next().unwrap_or_default());
    if title.is_empty() { clean(exe.rsplit_once('.').map_or(exe, |e| e.0)) } else { title }
}

/// The game in the name of a clip: `Game_2026-12-28_20-15-00_screen1…`.
pub fn of(clip: &str) -> Option<&str> {
    let mut parts = clip.split("_screen").next()?.rsplitn(3, '_');
    let (time, date) = (parts.next()?, parts.next()?);
    let numbers = |t: &str, n: usize| t.len() == n && t.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    parts.next().filter(|g| !g.is_empty() && numbers(time, 8) && numbers(date, 10))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_name_their_clips() {
        assert_eq!(name("NieR:Automata™", "x.exe"), "NieR Automata");
        assert_eq!(name("Minecraft 1.21 - Multiplayer (3rd-party Server)", "javaw.exe"), "Minecraft 1.21");
        assert_eq!((name("", "hl2.exe"), name(" ... ", "a_b.exe")), ("hl2".into(), "a b".into()));
        for title in ["Overwatch", "لعبة عربية", "My_Game / 2"] {
            let game = name(title, "x.exe");
            assert_eq!(of(&format!("{game}_2026-12-28_20-15-00_screen1_replay_edit2.mp4")), Some(game.as_str()));
        }
        assert_eq!([of("2026-12-28_20-15-00_screen1.mp4"), of("holiday_in_the_sun.mp4"), of("x.mp4")], [None; 3]);
    }

    #[test]
    fn missing_games_are_told_once() {
        let (mut m, game) = (Missing::default(), |pid| Some((pid, "A".to_string())));
        assert_eq!((m.look(game(1)), m.look(None)), (None, None)); // only passing through
        assert_eq!((m.look(game(1)), m.look(game(1)), m.look(game(1))), (None, Some(Tell::Sound("A".into())), None));
        assert_eq!((m.look(None), m.look(None)), (Some(Tell::Words("A".into())), None));
        assert_eq!((m.look(game(1)), m.look(game(1)), m.look(None)), (None, None, None)); // the same game again
        assert_eq!((m.look(game(2)), m.look(game(2))), (None, Some(Tell::Sound("A".into())))); // started anew
    }

    #[test]
    fn games_are_forgotten() {
        let g = Games { seen: vec![None, Some(("A".into(), now() - 20 * 10_000_000))], ..Games::default() };
        assert_eq!((g.on(1, 30), g.on(1, 10), g.on(0, 30), g.on(7, 30)), (Some("A"), None, None, None));
    }
}
