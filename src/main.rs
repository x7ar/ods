#![windows_subsystem = "windows"]
//! Tray program: one hotkey per screen saves its last minutes, another starts and stops its recording.
#[macro_use]
mod lang;
mod autostart;
mod chime;
mod config;
mod editor;
mod games;
mod journal;
mod record;
mod studio;
mod ui;
mod update;

use chime::When;
use config::{Config, Key, Replay};
use editor::{export, page};
pub use journal::log;
use lang::tr;
use record::audio::{self, now};
use record::capture::Capture;
use record::mp4;
use record::screens::{CHANGES, screens, taken_over};
use record::store::{self, Event};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use ui::{note, overlay, pages};
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const WM_TRAY: u32 = WM_APP;
/// Sent by a recording thread as it ends; wparam is the screen index.
const WM_ENDED: u32 = WM_APP + 1;
/// Asks the running program to open its window.
const WM_SHOW: u32 = WM_APP + 2;
/// A command from the window; lparam is a boxed String.
pub const WM_UI: u32 = WM_APP + 3;
/// Something for the window from a working thread; see `ui::later`.
pub const WM_SCRIPT: u32 = WM_APP + 4;
/// What became of a clip or a recording; lparam is a boxed `Event`.
const WM_EVENT: u32 = WM_APP + 5;
/// About a new version; lparam is a boxed `update::News`.
const WM_UPDATE: u32 = WM_APP + 6;
/// How often to look for games, in milliseconds.
const GAME_CHECK: u32 = 2000;
/// A screen that wakes or changes its mode cannot be captured for a moment. After this many failures
/// in a row it is something else: the user hears of it, and the next tries take their time.
const TRIES: u32 = 6;
pub const SETTINGS: &str = "ods.ini";
const MENU_FOLDER: usize = 100;
const MENU_WINDOW: usize = 101;
const MENU_EXIT: usize = 102;
const MENU_SAVE: usize = 103;
/// In the tray menu, plus the screen's index.
const MENU_SCREEN: usize = 200;
/// Hotkey ids: 0 saves every screen, then come the keys that save one, and from here those that record one.
const RECORD: usize = 32;

/// Windows has turned the screens off. Some of them then come and go every few seconds.
static DARK: AtomicBool = AtomicBool::new(false);

pub struct App {
    pub cfg: Config,
    /// One slot per screen, for its last minutes and its recording.
    pub captures: Vec<Option<Capture>>,
    /// The game from the list that is open now.
    pub game: Option<String>,
    /// What was played lately, on which screen.
    played: games::Games,
    /// A game that cannot be captured.
    missing: games::Missing,
    /// Names given to files that may not be there yet.
    given: Vec<PathBuf>,
    /// Hotkeys another program already owns.
    pub taken: Vec<Key>,
    /// A newer version that the user has not answered yet.
    pub update: Option<update::New>,
    /// It is being installed.
    pub updating: bool,
    /// When to look for one again.
    next_look: i64,
    /// Hotkeys work; they do not while the user chooses a new one.
    listening: bool,
    /// Clips that are being written.
    saving: usize,
    /// Screens whose clips were written meanwhile, counted from 1, if the user was not told at once.
    saved: Vec<u32>,
    late: bool,
    /// `DARK`, as it was last acted on.
    dark: bool,
    /// Do not start captures by ourselves before this time, after one failed.
    paused: Option<i64>,
    /// How many captures failed in a row.
    failed: u32,
    idle: HICON,
    keeping: HICON,
    active: HICON,
}

pub fn beside_program(name: &str) -> PathBuf {
    std::env::current_exe().unwrap_or_default().with_file_name(name)
}

fn stamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}_{:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

impl App {
    /// Whether this screen's last minutes should be kept now.
    pub fn keeps(&self, index: usize) -> bool {
        let now = match self.cfg.replay {
            Replay::Always => true,
            Replay::Games => self.game.is_some(),
            Replay::Off => false,
        };
        now && self.cfg.replay_screens.contains(&(index as u32 + 1))
    }

    fn start(&mut self, hwnd: HWND, index: usize) -> bool {
        let list = screens();
        let Some(screen) = list.get(index) else { return false };
        let window = hwnd.0 as isize;
        let post = move |msg, w: usize, l: isize| _ = unsafe { PostMessageW(Some(HWND(window as _)), msg, WPARAM(w), LPARAM(l)) };
        let event = move |e| post(WM_EVENT, 0, Box::into_raw(Box::new(e)) as isize);
        let capture = Capture::start(index, screen, &self.cfg, event, move || post(WM_ENDED, index, 0));
        capture.keep(if self.keeps(index) { self.cfg.replay_seconds } else { 0 });
        log(&format!("screen {}: starting, with its last {} s kept: {}", index + 1, self.cfg.replay_seconds, self.keeps(index)));
        self.captures[index] = Some(capture);
        true
    }

    /// Starts and stops captures so that they match the settings, the game and the screens there are.
    fn follow(&mut self, hwnd: HWND) {
        let count = screens().len();
        if self.captures.len() < count {
            self.captures.resize_with(count, || None);
        }
        for i in 0..self.captures.len() {
            let keeps = i < count && self.keeps(i);
            match &self.captures[i] {
                Some(c) if c.recording.is_none() && (!keeps || !c.cfg.same_capture(&self.cfg, i)) => c.stop(),
                Some(c) => c.keep(if keeps { self.cfg.replay_seconds } else { 0 }),
                // After a failure, wait a little before trying again.
                None if keeps && !DARK.load(Relaxed) && self.paused.is_none_or(|t| now() > t) => {
                    let _ = std::fs::create_dir_all(&self.cfg.folder);
                    self.start(hwnd, i);
                }
                None => {}
            }
        }
        self.tray(hwnd, NIM_MODIFY, None);
    }

    /// Starts or ends the recording of one screen.
    fn toggle(&mut self, hwnd: HWND, index: usize) {
        self.follow(hwnd);
        if index >= self.captures.len() {
            return self.notify(hwnd, &no_screen(index));
        }
        let keeps = self.keeps(index);
        if let Some(c) = self.captures[index].as_mut().filter(|c| c.recording.is_some()) {
            c.stop_record();
            if !keeps {
                c.stop();
            }
            self.chime(When::Stop);
            self.note_record(note::STOPPED, index);
        } else {
            self.record(hwnd, index);
        }
        self.tray(hwnd, NIM_MODIFY, None);
    }

    fn record(&mut self, hwnd: HWND, index: usize) {
        if let Err(e) = std::fs::create_dir_all(&self.cfg.folder) {
            return self.notify(hwnd, &format!("{}: {e}", self.cfg.folder.display()));
        }
        if self.captures[index].is_none() && !self.start(hwnd, index) {
            return self.notify(hwnd, &no_screen(index));
        }
        // shortcut: a game that opens after its recording began is not in the name.
        let path = self.new_file(index, "", 10);
        log(&format!("screen {}: recording to {}", index + 1, path.display()));
        if let Some(c) = &mut self.captures[index] {
            c.record(path);
        }
        self.chime(When::Start);
        self.note_record(note::STARTED, index);
    }

    fn note_record(&self, title: &'static str, index: usize) {
        if self.cfg.notes_record {
            note::show(title, pages::screen_name(index), &self.cfg);
        }
    }

    /// Keeps the last minutes of one screen, or of every screen that has them.
    fn save(&mut self, hwnd: HWND, which: Option<usize>) {
        let asked = which.map_or(0..self.captures.len(), |i| i..i + 1);
        let on: Vec<usize> = asked.filter(|i| self.captures.get(*i).is_some_and(Option::is_some) && self.keeps(*i)).collect();
        if on.is_empty() {
            let n = which.map_or(0, |i| i + 1);
            let text = match (which, self.cfg.replay) {
                (Some(i), _) if i >= screens().len() => no_screen(i),
                (Some(i), _) if self.keeps(i) => {
                    say!("الشاشة {n} توها تبدأ. جرّب بعد ثواني.", "Screen {n} is just starting. Try again in a few seconds.")
                }
                (_, Replay::Games) if self.game.is_none() => "آخر الدقايق يشتغل وقت الألعاب بس. تقدر تخليه دايم من الإعدادات.".into(),
                (Some(_), Replay::Always | Replay::Games) => say!(
                    "آخر الدقايق مطفي للشاشة {n}. شغّله من الصفحة الرئيسية.",
                    "Replay is off for screen {n}. Turn it on from the home page."
                ),
                _ => "حفظ آخر الدقايق مطفي. شغّله من الصفحة الرئيسية.".into(),
            };
            return self.notify(hwnd, &text);
        }
        self.saving += on.len();
        for i in &on {
            log(&format!("screen {}: asked to save its last {} s", i + 1, self.cfg.replay_seconds));
        }
        // What is kept waits safely on the disk or in memory, so the user hears at once that it is theirs, and
        // the file is put together behind the game. Should that fail after all, they hear of that as well.
        let kept: Vec<_> = on.iter().filter_map(|i| self.captures[*i].as_ref()).map(|c| &c.kept).collect();
        let shortest = kept.iter().map(|k| k.time.load(Relaxed)).min().unwrap_or(0);
        let room = ui::free_space(&self.cfg.folder).is_none_or(|free| free / 2 > kept.iter().map(|k| k.bytes.load(Relaxed)).sum());
        if shortest > 0 && room && !self.late {
            let seconds = (shortest as f64 / 1e7).min(self.cfg.replay_seconds as f64);
            self.tell_saved(on.iter().map(|i| *i as u32 + 1).collect(), seconds);
        } else {
            self.late = true;
        }
        self.played.look(&self.cfg.route, &self.cfg.games);
        for i in on {
            let path = self.new_file(i, "_replay", self.cfg.replay_seconds);
            if let Some(c) = &self.captures[i] {
                c.save(path, self.cfg.replay_seconds);
            }
        }
    }

    /// Says that the last `seconds` of these screens, counted from 1, are saved.
    fn tell_saved(&self, mut which: Vec<u32>, seconds: f64) {
        self.chime(When::Saved);
        // Right after the start there is less than the whole length.
        let had = pages::last(if seconds < 60.0 { seconds.round() } else { (seconds / 30.0).round() * 30.0 } as u32);
        which.sort();
        which.dedup();
        let which: Vec<_> = which.iter().map(u32::to_string).collect();
        let which = which.join(if lang::english() { " and " } else { " و" });
        if self.cfg.notes {
            note::show(note::SAVED, say!("الشاشة {which} · {had}", "Screen {which} · {had}"), &self.cfg);
        }
        ui::toast(&say!("الشاشة {which}: انحفظ {had}", "Screen {which}: saved the {had}"));
        log(&format!("told the user that screen {which} is saved"));
    }

    /// `ago` is how many seconds back a game still counts.
    fn new_file(&mut self, index: usize, kind: &str, ago: u32) -> PathBuf {
        let game = self.played.on(index, ago).map_or(String::new(), |g| format!("{g}_"));
        let name = format!("{game}{}_screen{}{kind}", stamp(), index + 1);
        let free = |n: &u32| self.cfg.folder.join(if *n == 1 { format!("{name}.mp4") } else { format!("{name}-{n}.mp4") });
        // Two saves can fall into the same second, before the first has begun its file.
        self.given.retain(|p| !p.exists());
        let path = (1..).map(|n| free(&n)).find(|p| !p.exists() && !self.given.contains(p)).unwrap();
        self.given.push(path.clone());
        path
    }

    fn event(&mut self, hwnd: HWND, event: Event) {
        match event {
            Event::Saved(Ok(path)) => {
                self.saving = self.saving.saturating_sub(1);
                if self.late {
                    self.saved.extend(path.file_name().and_then(|n| ui::describe(&n.to_string_lossy()).1));
                    if self.saving == 0 {
                        let had = mp4::info(&path).map_or(self.cfg.replay_seconds as f64, |i| i.seconds);
                        let which = std::mem::take(&mut self.saved);
                        self.tell_saved(which, had);
                        self.late = false;
                    }
                }
            }
            Event::Saved(Err(e)) => {
                self.saving = self.saving.saturating_sub(1);
                if self.saving == 0 {
                    (self.late, self.saved) = (false, vec![]);
                }
                self.notify(hwnd, &say!("ما انحفظ المقطع: {e}", "The clip was not saved: {e}"));
            }
            Event::Trouble(e) => self.notify(hwnd, &e),
        }
    }

    /// Notices a game that no capture can see, so that the player learns of it before the clip shows it.
    fn check_missing(&mut self, hwnd: HWND) {
        let full = unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN);
        let list = if full { screens() } else { vec![] };
        let on = |i: usize| self.captures.get(i).is_some_and(Option::is_some);
        let game = list.iter().enumerate().find(|(i, s)| on(*i) && taken_over(s)).map(|(i, s)| {
            // Not the window in front: that can be on another screen.
            let middle = POINT { x: (s.rect.left + s.rect.right) / 2, y: (s.rect.top + s.rect.bottom) / 2 };
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(WindowFromPoint(middle), Some(&mut pid)) };
            (pid, self.played.on(i, 60).unwrap_or(tr("اللعبة")).to_string())
        });
        match self.missing.look(game) {
            Some(games::Tell::Sound(name)) => {
                log(&format!("{name} has its screen to itself (exclusive full screen): it is missing from the picture"));
                self.chime(When::Error);
            }
            Some(games::Tell::Words(name)) => {
                self.notify(
                    hwnd,
                    &say!(
                        "{name} ما تطلع بالتسجيل، لأنها ماسكة الشاشة لحالها. من إعدادات اللعبة حوّل Fullscreen إلى Borderless.",
                        "{name} is missing from the recording: it takes the screen for itself. In its settings, change Fullscreen to Borderless."
                    ),
                );
                if self.cfg.notes {
                    note::show(note::MISSING, tr("حوّلها إلى Borderless").to_string(), &self.cfg);
                }
            }
            None => {}
        }
    }

    /// Follows the listed games: when one opens or closes, replays may start or stop.
    fn check_games(&mut self, hwnd: HWND) {
        if self.cfg.games.is_empty() && self.game.is_none() {
            return;
        }
        let game = running_game(&audio::processes(), &self.cfg.games);
        if game.is_some() == self.game.is_some() {
            return;
        }
        log(&format!("listed game: {}", game.as_deref().unwrap_or("closed")));
        self.game = game;
        self.follow(hwnd);
        ui::push(self);
    }

    fn register_hotkeys(&mut self, hwnd: HWND, on: bool) {
        self.taken.clear();
        self.listening = on;
        for id in 0..2 * RECORD as i32 {
            let _ = unsafe { UnregisterHotKey(Some(hwnd), id) };
        }
        if !on {
            return;
        }
        let count = screens().len();
        let all = [(0, true, self.cfg.replay_key)].into_iter();
        let save = (0..RECORD - 1).zip(&self.cfg.hotkeys).map(|(i, k)| (i + 1, i < count, *k));
        let record = (0..RECORD).zip(&self.cfg.record_keys).map(|(i, k)| (RECORD + i, i < count, *k));
        for (id, needed, k) in all.chain(save).chain(record).filter(|k| k.2 != Key::NONE) {
            if unsafe { RegisterHotKey(Some(hwnd), id as i32, MOD_NOREPEAT | HOT_KEY_MODIFIERS(k.mods), k.code) }.is_err() && needed {
                self.taken.push(k);
            }
        }
        if !self.taken.is_empty() {
            let keys: Vec<_> = self.taken.iter().map(Key::to_string).collect();
            self.notify(
                hwnd,
                &say!(
                    "هذي الأزرار محجوزة من برنامج ثاني: {}. اختر غيرها من الإعدادات.",
                    "Another program already uses these keys: {}. Choose others in the settings.",
                    keys.join(", ")
                ),
            );
        }
    }

    /// Applies and saves one setting from the window.
    fn set(&mut self, hwnd: HWND, line: &str) {
        let mut new = self.cfg.clone();
        let done = new.set(line).and_then(|_| if new.autostart != self.cfg.autostart { autostart::set(new.autostart) } else { Ok(()) });
        if let Err(e) = done.and_then(|_| new.save(&beside_program(SETTINGS))) {
            return self.notify(hwnd, &say!("ما انحفظ الإعداد: {e}", "The setting was not saved: {e}"));
        }
        journal::changes(&self.cfg, &new).iter().for_each(|c| log(c));
        let old = std::mem::replace(&mut self.cfg, new);
        if (&old.route, old.mic_volume) != (&self.cfg.route, self.cfg.mic_volume) {
            audio::set_route(&self.cfg.route, self.cfg.mic_volume);
        }
        if (&old.layers, &old.hidden, old.layers_apart) != (&self.cfg.layers, &self.cfg.hidden, self.cfg.layers_apart) {
            studio::set(&self.cfg);
        }
        lang::set(self.cfg.english);
        let keys = |c: &Config| (c.replay_key, c.hotkeys.clone(), c.record_keys.clone());
        if self.listening && keys(&old) != keys(&self.cfg) {
            self.register_hotkeys(hwnd, true);
        }
        // So that the user sees and hears what they chose.
        if (old.note_look, old.note_place) != (self.cfg.note_look, self.cfg.note_place) {
            note::show(note::SAVED, say!("الشاشة 1 · {}", "Screen 1 · {}", pages::last(self.cfg.replay_seconds)), &self.cfg);
        }
        if (old.sound_volume, &old.sound_saved) != (self.cfg.sound_volume, &self.cfg.sound_saved) {
            self.chime(When::Saved);
        } else if old.sound_start != self.cfg.sound_start {
            self.chime(When::Start);
        } else if old.sound_stop != self.cfg.sound_stop {
            self.chime(When::Stop);
        }
        if old.games != self.cfg.games {
            self.game = running_game(&audio::processes(), &self.cfg.games);
        }
        (self.paused, self.failed) = (None, 0);
        self.follow(hwnd);
    }

    /// A command from the window.
    fn command(&mut self, hwnd: HWND, text: &str) {
        let (verb, rest) = text.split_once(' ').unwrap_or((text, ""));
        let file = || ui::recording(&self.cfg.folder, rest);
        match verb {
            "toggle" => {
                if let Ok(i) = rest.parse::<usize>()
                    && i < screens().len()
                {
                    self.toggle(hwnd, i);
                }
            }
            "set" => self.set(hwnd, rest),
            "update" => self.update(hwnd, rest),
            "folder" => self.open_folder(),
            "log" => show_file(&beside_program(journal::FILE)),
            "open" => _ = file().map(|f| open(&f)),
            "reveal" => {
                if let Some(f) = file() {
                    show_file(&f);
                }
            }
            "delete" => {
                // Several names have a / between them, which no name can contain.
                let files: Vec<_> = rest.split('/').filter_map(|n| ui::recording(&self.cfg.folder, n)).collect();
                let done = ui::recycle(&files);
                let (left, gone): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.exists());
                for f in &gone {
                    let _ = std::fs::remove_file(page::notes_file(&f.file_name().unwrap_or_default().to_string_lossy()));
                }
                let tapes: Vec<_> = gone.iter().map(|f| studio::tape::file(f)).filter(|f| f.exists()).collect();
                ui::recycle(&tapes);
                if !done || !left.is_empty() {
                    self.notify(hwnd, "ما قدرت أحذف التسجيل، ممكن إنه مفتوح في برنامج ثاني.");
                }
            }
            "save" => self.save(hwnd, rest.parse().ok()),
            "keys" => self.register_hotkeys(hwnd, rest == "on"),
            // Shows and plays what comes when a clip is saved, without saving one.
            "try" => {
                self.chime(When::Saved);
                note::show(note::SAVED, say!("الشاشة 1 · {}", "Screen 1 · {}", pages::last(self.cfg.replay_seconds)), &self.cfg);
            }
            _ => {} // "refresh": the push below is the answer.
        }
        ui::push(self);
    }

    fn open_folder(&self) {
        let _ = std::fs::create_dir_all(&self.cfg.folder);
        open(&self.cfg.folder);
    }

    fn ended(&mut self, hwnd: HWND, index: usize) {
        let Some(c) = self.captures[index].take() else { return };
        let (recording, started) = (c.recording.is_some(), c.started);
        let lasted = now() - started > 50_000_000;
        let result = c.join();
        self.failed = if result.is_err() && !lasted { self.failed + 1 } else { 0 };
        if let Err(e) = result {
            log(&format!("screen {}: {e}", index + 1));
            if lasted && recording {
                // Windows interrupted the capture: go on in a new file.
                self.record(hwnd, index);
                return self.tray(hwnd, NIM_MODIFY, None);
            }
            if !lasted {
                // Trying again at once would not help.
                self.paused = Some(now() + if self.failed < TRIES { 10_000_000 } else { 300_000_000 });
            }
            if self.failed == TRIES || !lasted && recording {
                self.notify(hwnd, &say!("توقف تصوير الشاشة {}: {e}", "Capturing screen {} stopped: {e}", index + 1));
            }
        }
        self.follow(hwnd);
    }

    fn stop_all(&mut self) {
        self.captures.iter().flatten().for_each(Capture::stop);
        for c in self.captures.iter_mut().filter_map(Option::take) {
            let _ = c.join();
        }
    }

    fn chime(&self, when: When) {
        let name = match when {
            When::Saved => &self.cfg.sound_saved,
            When::Start => &self.cfg.sound_start,
            When::Stop => &self.cfg.sound_stop,
            When::Error => chime::SOFT,
        };
        if self.cfg.sounds {
            chime::play(when, name, self.cfg.sound_volume);
        }
    }

    /// Asks GitHub for a newer version.
    fn look(&mut self, hwnd: HWND, asked: bool) {
        const HOUR: i64 = 36_000_000_000;
        self.next_look = now() + 24 * HOUR;
        if !self.updating {
            update::look(asked, tell(hwnd));
        }
    }

    fn news(&mut self, hwnd: HWND, news: update::News) {
        match news {
            update::News::Looked(Ok(Some(new)), asked) => {
                if !asked && (new.version == self.cfg.skip_version || self.update.as_ref() == Some(&new)) {
                    return;
                }
                if !asked {
                    let text = say!(
                        "فيه نسخة جديدة {}. اضغط هنا إذا تبي تحدّث.",
                        "Version {} is out. Click here if you want to update.",
                        new.version
                    );
                    self.tray(hwnd, NIM_MODIFY, Some(&text));
                }
                log(&format!("version {} is out", new.version));
                self.update = Some(new);
            }
            update::News::Looked(Ok(None), true) => ui::toast("عندك آخر نسخة."),
            update::News::Looked(Err(e), true) => ui::toast(&e),
            update::News::Looked(Err(e), false) => log(&format!("update: {e}")),
            update::News::Looked(Ok(None), false) => {}
            update::News::Failed(e) => {
                self.updating = false;
                self.notify(hwnd, &say!("ما تم التحديث: {e}", "The update did not work: {e}"));
            }
        }
    }

    /// The user's answer about the new version.
    fn update(&mut self, hwnd: HWND, answer: &str) {
        match answer {
            "look" => self.look(hwnd, true),
            "no" => {
                if let Some(new) = self.update.take() {
                    self.set(hwnd, &format!("skip_version = {}", new.version));
                }
            }
            _ if self.updating => {}
            // The update closes the program, which would cut these off.
            _ if self.captures.iter().flatten().any(|c| c.recording.is_some()) || export::busy() || self.saving > 0 => {
                self.notify(hwnd, "فيه تسجيل أو تصدير شغال. خله يخلص وبعدها حدّث.");
            }
            _ => {
                if let Some(new) = self.update.clone() {
                    log(&format!("updating to {}", new.version));
                    self.updating = true;
                    update::install(new, tell(hwnd));
                }
            }
        }
    }

    fn notify(&self, hwnd: HWND, text: &str) {
        let text = tr(text);
        log(text);
        self.chime(When::Error);
        ui::toast(text);
        self.tray(hwnd, NIM_MODIFY, Some(text));
    }

    fn tray(&self, hwnd: HWND, action: NOTIFY_ICON_MESSAGE, balloon: Option<&str>) {
        let on: Vec<_> = (1..)
            .zip(&self.captures)
            .filter(|(_, c)| c.as_ref().is_some_and(|c| c.recording.is_some()))
            .map(|(i, _)| i.to_string())
            .collect();
        // Losing the screens would end a recording, and somebody who plays with a controller or
        // watches a film touches neither mouse nor keyboard.
        let awake = if on.is_empty() { ES_CONTINUOUS } else { ES_CONTINUOUS | ES_DISPLAY_REQUIRED };
        unsafe { SetThreadExecutionState(awake) };
        let kept = (0..self.captures.len()).any(|i| self.captures[i].is_some() && self.keeps(i));
        let tip = if !on.is_empty() {
            say!("يسجل الشاشة: {}", "Recording screen: {}", on.join(" + "))
        } else if kept {
            say!("يحفظ {}", "Keeping the {}", pages::last(self.cfg.replay_seconds))
        } else {
            tr("ODS جاهز").to_string()
        };
        let mut n = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: if !on.is_empty() {
                self.active
            } else if kept {
                self.keeping
            } else {
                self.idle
            },
            ..Default::default()
        };
        let put = |to: &mut [u16], s: &str| {
            let room = to.len() - 1;
            for (t, c) in to[..room].iter_mut().zip(s.encode_utf16()) {
                *t = c;
            }
        };
        put(&mut n.szTip, &tip);
        if let Some(text) = balloon {
            n.uFlags |= NIF_INFO;
            put(&mut n.szInfoTitle, "ODS");
            put(&mut n.szInfo, text);
        }
        let _ = unsafe { Shell_NotifyIconW(action, &n) };
        overlay::show(self);
    }

    fn menu(&self) -> Result<HMENU> {
        unsafe {
            let m = CreatePopupMenu()?;
            AppendMenuW(m, MF_STRING, MENU_WINDOW, &HSTRING::from(tr("افتح ODS")))?;
            let _ = SetMenuDefaultItem(m, MENU_WINDOW as u32, 0);
            let list = screens();
            let key = |k: Option<&Key>| k.map(|k| format!("\t{}", k.shown())).unwrap_or_default();
            let last = pages::last(self.cfg.replay_seconds);
            for i in (0..list.len()).filter(|i| self.keeps(*i)) {
                let text = say!("احفظ {last} للشاشة {}{}", "Save the {last} of screen {}{}", i + 1, key(self.cfg.hotkeys.get(i)));
                AppendMenuW(m, MF_STRING, MENU_SCREEN + i, &HSTRING::from(text))?;
            }
            let text = say!("احفظ {last} لكل الشاشات{}", "Save the {last} of every screen{}", key(Some(&self.cfg.replay_key)));
            AppendMenuW(m, MF_STRING, MENU_SAVE, &HSTRING::from(text))?;
            AppendMenuW(m, MF_SEPARATOR, 0, None)?;
            for (i, s) in list.iter().enumerate() {
                let on = self.captures.get(i).and_then(Option::as_ref).is_some_and(|c| c.recording.is_some());
                let (w, h) = (s.rect.right - s.rect.left, s.rect.bottom - s.rect.top);
                let verb = tr(if on { "أوقف" } else { "سجّل" });
                let main = if s.primary { tr("، الأساسية") } else { "" };
                let key = key(self.cfg.record_keys.get(i));
                let text = say!("{verb} الشاشة {} ({w}×{h}{main}){key}", "{verb} screen {} ({w}×{h}{main}){key}", i + 1);
                AppendMenuW(m, if on { MF_CHECKED } else { MF_STRING }, i + 1, &HSTRING::from(text))?;
            }
            AppendMenuW(m, MF_SEPARATOR, 0, None)?;
            AppendMenuW(m, MF_STRING, MENU_FOLDER, &HSTRING::from(tr("افتح مجلد التسجيلات")))?;
            AppendMenuW(m, MF_STRING, MENU_EXIT, &HSTRING::from(tr("خروج")))?;
            Ok(m)
        }
    }
}

/// Sends what became of an update to the main window, from any thread.
fn tell(hwnd: HWND) -> impl FnOnce(update::News) + Send + 'static {
    let window = hwnd.0 as isize;
    move |news| {
        let news = Box::into_raw(Box::new(news)) as isize;
        _ = unsafe { PostMessageW(Some(HWND(window as _)), WM_UPDATE, WPARAM(0), LPARAM(news)) };
    }
}

/// The first listed game that is running.
fn running_game(procs: &[(u32, u32, String)], games: &[String]) -> Option<String> {
    games.iter().find(|g| procs.iter().any(|p| p.2.eq_ignore_ascii_case(g))).cloned()
}

/// Shows the menu at the mouse and returns the chosen id (0 = nothing).
fn choose(hwnd: HWND, menu: HMENU) -> usize {
    unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // Without this the menu stays open when the user clicks elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let way = if lang::english() { TPM_LEFTALIGN } else { TPM_LAYOUTRTL };
        let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | way, p.x, p.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        id.0 as usize
    }
}

/// The program's own icon, with a dot in this colour in its corner.
fn sign(dot: Option<u32>) -> Result<HICON> {
    let mut pixels = ui::pictures::logo(32);
    for (i, p) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as i32 % 32 * 2 - 45, i as i32 / 32 * 2 - 45);
        let far = x * x + y * y;
        match dot {
            Some(color) if far < 15 * 15 => *p = (color | 0xff00_0000).to_le_bytes(),
            // A gap, so the dot stands out on the green.
            Some(_) if far < 20 * 20 => *p = [0; 4],
            _ => {}
        }
    }
    unsafe { CreateIcon(None, 32, 32, 1, 32, [0u8; 128].as_ptr(), pixels.as_ptr()) }
}

fn no_screen(index: usize) -> String {
    say!("ما فيه شاشة رقم {}", "There is no screen {}", index + 1)
}

/// Opens the folder of a file with the file selected.
fn show_file(path: &std::path::Path) {
    let select = format!("/select,\"{}\"", path.display());
    unsafe { ShellExecuteW(None, None, w!("explorer.exe"), &HSTRING::from(select), None, SW_SHOWNORMAL) };
}

fn open(path: &std::path::Path) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // Windows is shutting down: finish the files while it still lets us.
    if msg == WM_ENDSESSION && w.0 != 0 {
        log("Windows is shutting down");
        unsafe { SendMessageW(hwnd, WM_CLOSE, None, None) };
        return LRESULT(0);
    }
    thread_local!(static APP: std::cell::RefCell<Option<App>> = const { std::cell::RefCell::new(None) });
    thread_local!(static TASKBAR: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
    if msg == WM_CREATE {
        let cs = unsafe { &*(l.0 as *const CREATESTRUCTW) };
        let mut app = unsafe { Box::from_raw(cs.lpCreateParams as *mut App) };
        app.tray(hwnd, NIM_ADD, None);
        unsafe { SetTimer(Some(hwnd), 1, GAME_CHECK, None) };
        app.register_hotkeys(hwnd, true);
        app.follow(hwnd);
        TASKBAR.set(unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
        APP.with(|a| *a.borrow_mut() = Some(*app));
        return LRESULT(0);
    }
    // These two wait on the user or on Windows, so they run before the app is borrowed: hotkeys
    // must keep working meanwhile.
    let mut command = String::new();
    if msg == WM_UI {
        command = *unsafe { Box::from_raw(l.0 as *mut String) };
        if command == "pick" {
            let Some(folder) = ui::pick_folder() else { return LRESULT(0) };
            command = format!("set folder = {}", folder.display());
        }
        // What these are for only the window knows.
        let kinds = [("picture", ui::PICTURES), ("sound", ui::SOUNDS), ("model", ui::MODELS)];
        if let Some((what, kinds)) = kinds.into_iter().find(|k| k.0 == command) {
            if let Some(file) = ui::pick_file(kinds) {
                ui::later(move |u| u.picked(what, file));
            }
            return LRESULT(0);
        }
    }
    if msg == WM_POWERBROADCAST && w.0 as u32 == PBT_POWERSETTINGCHANGE {
        // Only this one setting was asked for: 0 is off, 1 on, 2 dimmed. The timer acts on it.
        let state = unsafe { (*(l.0 as *const POWERBROADCAST_SETTING)).Data[0] };
        log(&format!("Windows turned the screens {}", ["off", "on", "dim"].get(state as usize).unwrap_or(&"?")));
        DARK.store(state == 0, Relaxed);
        return LRESULT(1);
    }
    if msg == WM_POWERBROADCAST && [PBT_APMSUSPEND, PBT_APMRESUMEAUTOMATIC].contains(&(w.0 as u32)) {
        log(if w.0 as u32 == PBT_APMSUSPEND { "the computer goes to sleep" } else { "the computer woke up" });
        return LRESULT(1);
    }
    if msg == WM_SCRIPT {
        ui::run(l);
        return LRESULT(0);
    }
    if msg == WM_SHOW {
        let shown = ui::show(hwnd);
        APP.with(|a| {
            if let Some(app) = a.borrow().as_ref() {
                match shown {
                    Ok(()) => ui::push(app),
                    Err(e) => app.notify(hwnd, &say!("ما انفتحت الواجهة: {e}", "The window did not open: {e}")),
                }
            }
        });
        return LRESULT(0);
    }
    let handled = APP.with(|a| {
        let Ok(mut guard) = a.try_borrow_mut() else { return false };
        let Some(app) = guard.as_mut() else { return false };
        match msg {
            WM_HOTKEY => {
                match w.0 {
                    0 => app.save(hwnd, None),
                    n if n < RECORD => app.save(hwnd, Some(n - 1)),
                    n => app.toggle(hwnd, n - RECORD),
                }
                ui::push(app);
            }
            WM_ENDED => {
                app.ended(hwnd, w.0);
                ui::push(app);
            }
            WM_EVENT => {
                app.event(hwnd, *unsafe { Box::from_raw(l.0 as *mut Event) });
                ui::push(app);
            }
            WM_UPDATE => {
                app.news(hwnd, *unsafe { Box::from_raw(l.0 as *mut update::News) });
                ui::push(app);
            }
            WM_TIMER => {
                app.check_games(hwnd);
                app.played.look(&app.cfg.route, &app.cfg.games);
                app.check_missing(hwnd);
                studio::tape::keep(app.captures.iter().flatten().filter_map(|c| c.recording).min(), app.cfg.replay_seconds);
                if app.cfg.updates && now() > app.next_look {
                    app.look(hwnd, false);
                }
                let dark = DARK.load(Relaxed);
                let turned = std::mem::replace(&mut app.dark, dark) != dark;
                if turned && !dark {
                    log(&format!("screens now: {}", journal::describe(&screens())));
                    CHANGES.fetch_add(1, Relaxed);
                }
                if turned || app.paused.is_some_and(|t| now() > t) {
                    app.follow(hwnd);
                }
                ui::step_aside();
            }
            WM_UI => app.command(hwnd, &command),
            // The taskbar started after us (at logon) or restarted, and has lost the icon.
            m if m == TASKBAR.get() => app.tray(hwnd, NIM_ADD, None),
            WM_DISPLAYCHANGE => {
                // Dark screens may come and go every few seconds, for hours.
                if !DARK.load(Relaxed) {
                    log(&format!("screens changed: {}", journal::describe(&screens())));
                    CHANGES.fetch_add(1, Relaxed);
                }
                app.follow(hwnd);
                ui::push(app);
            }
            WM_CLOSE => {
                log("closing");
                app.stop_all();
                app.tray(hwnd, NIM_DELETE, None);
                log("closed");
                unsafe { PostQuitMessage(0) };
            }
            _ => return false,
        }
        true
    });
    if handled {
        return LRESULT(0);
    }
    if msg == WM_TRAY && [WM_LBUTTONUP, NIN_BALLOONUSERCLICK].contains(&(l.0 as u32)) {
        unsafe { _ = PostMessageW(Some(hwnd), WM_SHOW, WPARAM(0), LPARAM(0)) };
    }
    if msg == WM_TRAY && l.0 as u32 == WM_RBUTTONUP {
        // The menu runs its own message loop, so the app must not stay borrowed while it is open.
        let menu = APP.with(|a| a.borrow().as_ref().and_then(|app| app.menu().ok()));
        match menu.map_or(0, |m| choose(hwnd, m)) {
            0 => {}
            MENU_EXIT => unsafe { _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) },
            MENU_SAVE => unsafe { _ = PostMessageW(Some(hwnd), WM_HOTKEY, WPARAM(0), LPARAM(0)) },
            MENU_WINDOW => unsafe { _ = PostMessageW(Some(hwnd), WM_SHOW, WPARAM(0), LPARAM(0)) },
            MENU_FOLDER => APP.with(|a| {
                if let Some(app) = a.borrow().as_ref() {
                    app.open_folder();
                }
            }),
            n if n >= MENU_SCREEN => unsafe { _ = PostMessageW(Some(hwnd), WM_HOTKEY, WPARAM(n - MENU_SCREEN + 1), LPARAM(0)) },
            n => unsafe { _ = PostMessageW(Some(hwnd), WM_HOTKEY, WPARAM(RECORD + n - 1), LPARAM(0)) },
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn fail(text: &str) -> ! {
    log(text);
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("ODS"), MB_ICONERROR) };
    std::process::exit(1)
}

fn main() -> Result<()> {
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // The installer and the uninstaller ask for these.
    if let Some(on) = match std::env::args().nth(1).as_deref() {
        Some("--autostart") => Some(true),
        Some("--no-autostart") => Some(false),
        _ => None,
    } {
        if let Err(e) = autostart::set(on) {
            log(&format!("autostart: {e}"));
        }
        return Ok(());
    }
    let cfg = Config::load(&beside_program(SETTINGS))
        .unwrap_or_else(|e| fail(&format!("خطأ في ملف الإعدادات ods.ini\nError in the settings file ods.ini:\n{e}")));
    audio::set_route(&cfg.route, cfg.mic_volume);
    studio::set(&cfg);
    lang::set(cfg.english);
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };

    let args: Vec<String> = std::env::args().collect();
    let background = args.get(1).is_some_and(|a| a == "--background");
    unsafe {
        // Folder pickers and thumbnails need a single-threaded apartment.
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _single = CreateMutexW(None, false, w!("recorder-single-instance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Opening the program again just shows the one that is running.
            if let Ok(h) = FindWindowW(w!("recorder"), None) {
                // We were just started by the user, so we may hand the focus over.
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                PostMessageW(Some(h), WM_SHOW, WPARAM(0), LPARAM(0))?;
            }
            return Ok(());
        }
        journal::begin(&cfg, &screens());
        export::tidy();
        store::tidy(&cfg.folder);
        studio::tape::tidy(&cfg.folder);
        export::leftovers(&cfg.folder);
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: w!("recorder"), ..Default::default() };
        RegisterClassW(&class);
        if cfg.autostart && !background {
            // Repeated on every manual start, so the entry follows the program if it is moved.
            std::thread::spawn(|| autostart::set(true).unwrap_or_else(|e| log(&format!("autostart: {e}"))));
        }
        let app = App {
            cfg,
            captures: vec![],
            saving: 0,
            saved: vec![],
            late: false,
            dark: false,
            paused: None,
            failed: 0,
            game: None,
            played: Default::default(),
            missing: Default::default(),
            given: vec![],
            taken: vec![],
            update: None,
            updating: false,
            // Not while Windows is still busy starting.
            next_look: now() + 600_000_000,
            listening: false,
            idle: sign(None)?,
            keeping: sign(Some(0xffb547))?,
            active: sign(Some(0xf2555a))?,
        };
        let data = Box::into_raw(Box::new(app)) as _;
        let none = WINDOW_STYLE(0);
        let hwnd =
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("recorder"), w!("recorder"), none, 0, 0, 0, 0, None, None, Some(instance), Some(data))?;
        if let Err(e) = RegisterPowerSettingNotification(HANDLE(hwnd.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE) {
            log(&format!("screen power: {e}"));
        }
        if !background {
            PostMessageW(Some(hwnd), WM_SHOW, WPARAM(0), LPARAM(0))?;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        MFShutdown()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_running_game() {
        let procs = [(1, 0, "explorer.exe".to_string()), (2, 1, "Game.EXE".to_string())];
        let games = |g: &[&str]| g.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(running_game(&procs, &games(&["other.exe", "game.exe"])).as_deref(), Some("game.exe"));
        assert_eq!(running_game(&procs, &games(&["other.exe"])), None);
    }
}
