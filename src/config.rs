//! Settings: `key = value` lines in recorder.ini next to the program. The window edits the same file.
use crate::chime;
use crate::studio::{self, Layer};
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_SHIFT};
use windows::Win32::UI::Shell::{FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

/// A key with the modifiers held with it, as Windows numbers them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub mods: u32,
    pub code: u32,
}

const MODS: [(&str, u32); 3] = [("Ctrl", MOD_CONTROL.0), ("Alt", MOD_ALT.0), ("Shift", MOD_SHIFT.0)];
const NAMED: [(&str, u32); 16] = [
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Insert", 0x2d),
    ("Delete", 0x2e),
    ("Pause", 0x13),
    ("ScrollLock", 0x91),
    ("Num*", 0x6a),
    ("Num+", 0x6b),
    ("Num-", 0x6d),
    ("Num/", 0x6f),
];

impl Key {
    /// No key at all.
    pub const NONE: Key = Key { mods: 0, code: 0 };

    pub const fn f(n: u32) -> Key {
        Key { mods: 0, code: 0x6f + n }
    }

    /// Whether it can be a hotkey: plain letters and digits would stop working everywhere else,
    /// and Windows keeps F12 for itself.
    pub fn allowed(self) -> bool {
        let typing = matches!(self.code, 0x30..=0x39 | 0x41..=0x5a);
        self.code != 0x7b && self.name().is_some() && !(typing && self.mods & (MOD_CONTROL.0 | MOD_ALT.0) == 0)
    }

    /// For the window, which leaves out missing keys.
    pub fn shown(self) -> String {
        if self == Key::NONE { String::new() } else { self.to_string() }
    }

    fn name(self) -> Option<String> {
        match self.code {
            0 => Some("none".into()),
            0x70..=0x87 => Some(format!("F{}", self.code - 0x6f)),
            0x30..=0x39 | 0x41..=0x5a => Some((self.code as u8 as char).to_string()),
            0x60..=0x69 => Some(format!("Num{}", self.code - 0x60)),
            code => NAMED.iter().find(|n| n.1 == code).map(|n| n.0.to_string()),
        }
    }

    fn parse(text: &str) -> Option<Key> {
        if text.eq_ignore_ascii_case("none") {
            return Some(Key::NONE);
        }
        let mut key = Key::NONE;
        // "Num+" ends with the separator itself.
        let (mods, name) = text[..text.len().max(1) - 1].rfind('+').map_or(("", text), |i| (&text[..i], &text[i + 1..]));
        for m in mods.split('+').filter(|m| !m.is_empty()) {
            key.mods |= MODS.iter().find(|n| n.0.eq_ignore_ascii_case(m.trim()))?.1;
        }
        let name = name.trim();
        key.code = (0x13..0x92).find(|c| Key { mods: 0, code: *c }.name().is_some_and(|n| n.eq_ignore_ascii_case(name)))?;
        key.allowed().then_some(key)
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        for (name, _) in MODS.iter().filter(|m| self.mods & m.1 != 0) {
            write!(f, "{name}+")?;
        }
        write!(f, "{}", self.name().unwrap_or_default())
    }
}

/// When the last minutes are kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Replay {
    Always,
    /// Only while a listed game is open.
    Games,
    Off,
}

/// What becomes of the microphone's two channels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MicMode {
    /// The same voice in both ears, even if the microphone only fills one.
    Mono,
    Stereo,
    /// Only this channel, in both ears.
    Left,
    Right,
}

impl MicMode {
    pub const ALL: [(MicMode, &str); 4] =
        [(MicMode::Mono, "mono"), (MicMode::Stereo, "stereo"), (MicMode::Left, "left"), (MicMode::Right, "right")];
}

/// How pictures are compressed. The later ones make smaller files and play in fewer places.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub const ALL: [(Codec, &str); 3] = [(Codec::H264, "h264"), (Codec::Hevc, "hevc"), (Codec::Av1, "av1")];
}

/// Programs that share one sound track.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: String,
    pub apps: Vec<String>,
    /// How loud it is recorded, in percent of how loud it is.
    pub volume: u32,
}

/// Which program is recorded into which track.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    /// The first one also takes every program that is not mentioned anywhere.
    pub groups: Vec<Group>,
    /// Programs that are not recorded.
    pub skip: Vec<String>,
}

pub const MOST_GROUPS: usize = 6;
/// The highest volume in percent, enough for a player that is turned down inside itself.
pub const LOUDEST: u32 = 1000;

/// Programs that play again what others play, often together with the microphone. Recorded, they
/// would put everything into one track. As they are written without spaces and signs.
const MIXERS: [&str; 13] = [
    "soundmanager",
    "voicemeeter",
    "wavelink",
    "steelseriessonar",
    "goxlr",
    "beacn",
    "nvidiabroadcast",
    "voicemod",
    "audiorepeater",
    "rodeconnect",
    "rodeunify",
    "obs64",
    "streamlabs",
];

impl Default for Route {
    fn default() -> Self {
        let group =
            |name: &str, apps: &[&str]| Group { name: name.into(), apps: apps.iter().map(|a| a.to_string()).collect(), volume: 100 };
        Route {
            groups: vec![
                group("اللعبة والباقي", &[]),
                group(
                    "المكالمات",
                    &[
                        "Discord.exe",
                        "DiscordCanary.exe",
                        "DiscordPTB.exe",
                        "ms-teams.exe",
                        "Zoom.exe",
                        "TeamSpeak.exe",
                        "ts3client_win64.exe",
                        "WhatsApp.exe",
                        "Skype.exe",
                    ],
                ),
                group("الموسيقى", &["Spotify.exe", "AppleMusic.exe", "Deezer.exe", "TIDAL.exe", "Anghami.exe", "vlc.exe"]),
                group("المتصفح", &["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe", "opera.exe"]),
            ],
            skip: vec![],
        }
    }
}

impl Route {
    pub fn is_mixer(exe: &str) -> bool {
        let plain: String = exe.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
        MIXERS.iter().any(|m| plain.contains(m))
    }

    /// The group this program belongs to, or nothing if it is not to be recorded.
    pub fn group(&self, exe: &str) -> Option<usize> {
        let has = |list: &[String]| list.iter().any(|a| a.eq_ignore_ascii_case(exe));
        let named = self.groups.iter().position(|g| has(&g.apps));
        named.or((!has(&self.skip) && !Route::is_mixer(exe)).then_some(0))
    }

    /// Moves a program to a group, or out of all of them.
    pub fn put(&mut self, exe: &str, to: Option<usize>) {
        let lists = self.groups.iter_mut().map(|g| &mut g.apps).chain([&mut self.skip]);
        lists.for_each(|l| l.retain(|a| !a.eq_ignore_ascii_case(exe)));
        // Where it goes by itself it needs no mention.
        if self.group(exe) != to {
            to.and_then(|g| self.groups.get_mut(g)).map_or(&mut self.skip, |g| &mut g.apps).push(exe.into());
        }
    }

    /// `name: a.exe / b.exe | other = 50: c.exe`, where the number is a volume. No file name can contain
    /// the signs between them.
    pub fn groups_text(&self) -> String {
        let group = |g: &Group| {
            let volume = if g.volume == 100 { String::new() } else { format!(" = {}", g.volume) };
            format!("{}{volume}: {}", g.name, g.apps.join(" / ")).trim_end().to_string()
        };
        self.groups.iter().map(group).collect::<Vec<_>>().join(" | ")
    }

    fn read_groups(text: &str) -> Option<Vec<Group>> {
        let group = |t: &str| {
            let (name, apps) = t.split_once(':')?;
            let (name, volume) = name.split_once('=').unwrap_or((name, "100"));
            let volume = volume.trim().parse().ok().filter(|v| *v <= LOUDEST)?;
            let apps = apps.split('/').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
            Some(Group { name: name.trim().into(), apps, volume }).filter(|g| !g.name.is_empty())
        };
        text.split('|').map(group).collect::<Option<Vec<_>>>().filter(|g| g.len() <= MOST_GROUPS)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub folder: PathBuf,
    pub replay: Replay,
    pub replay_seconds: u32,
    /// Screens (1 = primary) whose last minutes are kept.
    pub replay_screens: Vec<u32>,
    /// Saves the last minutes of every screen at once.
    pub replay_key: Key,
    /// Keep them in memory instead of on the disk.
    pub replay_ram: bool,
    /// Frames per second for each screen. The last one also covers any screens after it.
    pub fps: Vec<u32>,
    pub quality: u32,
    pub codec: Codec,
    /// Name of the graphics card that records, or empty for the one Windows takes.
    pub card: String,
    /// Pictures taller than this are made smaller; 0 keeps the screen's own size.
    pub height: u32,
    pub cursor: bool,
    pub mic: bool,
    /// Name of the microphone, or empty for the one Windows uses.
    pub mic_device: String,
    pub mic_mode: MicMode,
    /// One per screen: saves its last minutes.
    pub hotkeys: Vec<Key>,
    /// One per screen: starts and stops its recording.
    pub record_keys: Vec<Key>,
    pub route: Route,
    /// How loud the microphone is recorded, in percent of how loud it is.
    pub mic_volume: u32,
    /// What is laid over the recorded screens.
    pub layers: Vec<Layer>,
    /// Keep them beside the recording, so that the editor can still move them.
    pub layers_apart: bool,
    /// Programs that recordings do not show.
    pub hidden: Vec<String>,
    /// Start with Windows.
    pub autostart: bool,
    /// Programs that `Replay::Games` waits for.
    pub games: Vec<String>,
    /// Chime when something starts, stops or is saved.
    pub sounds: bool,
    /// 0 to 100.
    pub sound_volume: u32,
    /// Which sound says that a clip was saved, or that a recording began or ended; see `chime::play`.
    pub sound_saved: String,
    pub sound_start: String,
    pub sound_stop: String,
    /// Look for new versions once a day.
    pub updates: bool,
    /// The version the user does not want to hear about again.
    pub skip_version: String,
    /// Show a short note over the game when something is saved.
    pub notes: bool,
    /// Show one when a recording begins or ends as well.
    pub notes_record: bool,
    /// Index into `note::LOOKS`.
    pub note_look: u32,
    /// Index into `note::PLACES`.
    pub note_place: u32,
    /// Shows the microphone and what is recorded in a corner of the main screen.
    pub overlay: bool,
    /// Index into `CORNERS`.
    pub corner: u32,
    /// How loud the voice must be, from 0 to 100, for the overlay to turn green.
    pub voice_level: u32,
    pub english: bool,
    pub light: bool,
    /// The window's highlight colour, and its background if the user has chosen one.
    pub accent: u32,
    pub back: Option<u32>,
}

/// The user's Videos folder, wherever Windows keeps it.
fn videos() -> PathBuf {
    let path = unsafe { SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) };
    path.ok()
        .and_then(|p| unsafe {
            let text = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as _));
            text
        })
        .map_or_else(std::env::temp_dir, PathBuf::from)
}

impl Default for Config {
    fn default() -> Self {
        Config {
            folder: videos().join("Recorder"),
            replay: Replay::Always,
            replay_seconds: 300,
            replay_screens: vec![1, 2],
            replay_key: Key::f(8),
            replay_ram: false,
            // The game's screen stays smooth; the others get smaller files and less encoder work.
            fps: vec![60, 30],
            quality: 70,
            codec: Codec::H264,
            card: String::new(),
            height: 0,
            cursor: true,
            mic: true,
            mic_device: String::new(),
            mic_mode: MicMode::Mono,
            hotkeys: vec![Key::f(10), Key::f(9), Key::f(7), Key::f(6)],
            record_keys: [10, 9, 7, 6].map(|n| Key { mods: MOD_CONTROL.0, ..Key::f(n) }).to_vec(),
            route: Route::default(),
            mic_volume: 100,
            layers: vec![],
            layers_apart: false,
            hidden: vec![],
            autostart: true,
            games: vec![],
            sounds: true,
            sound_volume: 50,
            sound_saved: chime::TROPHY.into(),
            sound_start: chime::SOFT.into(),
            sound_stop: chime::SOFT.into(),
            updates: true,
            skip_version: String::new(),
            notes: true,
            notes_record: false,
            note_look: 0,
            note_place: 0,
            overlay: true,
            corner: 0,
            voice_level: 40,
            english: false,
            light: false,
            accent: ACCENTS[0],
            back: None,
        }
    }
}

pub const ACCENTS: [u32; 5] = [0xffb547, 0x4fd1b5, 0x7ab2ff, 0xb99aff, 0x8fd873];

/// `#ffb547`
fn colour(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))?;
    u32::from_str_radix(digits, 16).ok()
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        if !path.exists() {
            Config::default().save(path)?;
        }
        Config::parse(&std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        // Written beside the file first, so a crash cannot leave half a settings file.
        let new = path.with_extension("ini.new");
        std::fs::write(&new, self.to_text()).and_then(|_| std::fs::rename(&new, path)).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Every setting on a line of its own, for the log. Of the layers only their number, since the user writes in them.
    pub fn lines(&self) -> Vec<String> {
        let line = |l: &str| if l.starts_with("layers = ") { format!("layers = {}", self.layers.len()) } else { l.to_string() };
        self.to_text().lines().filter(|l| !l.starts_with('#')).map(line).collect()
    }

    fn to_text(&self) -> String {
        let yes = |b| if b { "yes" } else { "no" };
        let numbers = |list: &[u32]| list.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
        let keys = |list: &[Key]| list.iter().map(Key::to_string).collect::<Vec<_>>().join(", ");
        let mic_mode = MicMode::ALL.iter().find(|m| m.0 == self.mic_mode).map_or("", |m| m.1);
        let codec = Codec::ALL.iter().find(|c| c.0 == self.codec).map_or("", |c| c.1);
        let replay = match self.replay {
            Replay::Always => "always",
            Replay::Games => "games",
            Replay::Off => "off",
        };
        [
            ("مجلد الحفظ", "folder", self.folder.display().to_string()),
            ("حفظ آخر الدقايق: always أو games (وقت الألعاب فقط) أو off", "replay", replay.into()),
            ("كم ثانية ينحفظ", "replay_seconds", self.replay_seconds.to_string()),
            ("", "replay_screens", numbers(&self.replay_screens)),
            ("زر يحفظ آخر الدقايق لكل الشاشات مرة وحدة", "replay_key", self.replay_key.to_string()),
            ("yes يحفظ المؤقت بالرام بدل القرص", "replay_ram", yes(self.replay_ram).into()),
            ("إطارات كل شاشة بالترتيب، وآخر رقم للباقي", "fps", numbers(&self.fps)),
            ("الجودة من 1 إلى 100 (أعلى = أوضح وحجم أكبر)", "quality", self.quality.to_string()),
            ("الترميز: h264 أو hevc أو av1", "codec", codec.into()),
            ("كرت الشاشة اللي يصوّر، وفاضي يعني تلقائي", "card", self.card.clone()),
            ("أعلى ارتفاع للصورة، و0 يعني نفس الشاشة", "height", self.height.to_string()),
            ("", "cursor", yes(self.cursor).into()),
            ("", "mic", yes(self.mic).into()),
            ("اسم المايك، وفاضي يعني مايك ويندوز", "mic_device", self.mic_device.clone()),
            ("مستوى المايك، و100 يعني مثل ما هو", "mic_volume", self.mic_volume.to_string()),
            ("صوت المايك: mono أو stereo أو left أو right", "mic_mode", mic_mode.into()),
            ("زر حفظ آخر الدقايق لكل شاشة بالترتيب: الأولى هي الشاشة الأساسية، وnone يعني بدون زر", "hotkeys", keys(&self.hotkeys)),
            ("زر يبدأ تسجيل كل شاشة ويوقفه", "record_keys", keys(&self.record_keys)),
            (
                "مجموعات الأصوات، وكل مجموعة بمسار لحالها. الأولى تاخذ أي برنامج مو مكتوب، و\"= 50\" بعد الاسم يعني نص الصوت",
                "groups",
                self.route.groups_text(),
            ),
            ("برامج ما ينسجل صوتها", "skip", self.route.skip.join(" / ")),
            ("طبقات الاستديو، ترتبها من صفحة الاستديو", "layers", studio::write(&self.layers)),
            ("yes يخليها منفصلة عن الفيديو، عشان تحركها من المحرر", "layers_apart", yes(self.layers_apart).into()),
            ("برامج ما تظهر بالتسجيل أبد", "hidden", self.hidden.join(" | ")),
            ("يفتح مع ويندوز", "autostart", yes(self.autostart).into()),
            ("الألعاب", "games", self.games.join(" | ")),
            ("أصوات وإشعارات، ومستوى الصوت من 0 إلى 100", "sounds", yes(self.sounds).into()),
            ("", "sound_volume", self.sound_volume.to_string()),
            ("", "notes", yes(self.notes).into()),
            ("تنبيه لبداية التسجيل ونهايته، وشكل التنبيه (0 إلى 4)، ومكانه (0 إلى 5)", "notes_record", yes(self.notes_record).into()),
            ("", "note_look", self.note_look.to_string()),
            ("", "note_place", self.note_place.to_string()),
            ("صوت الحفظ وبداية التسجيل ونهايته: trophy أو soft أو اسم صوت من مجلد sounds", "sound_saved", self.sound_saved.clone()),
            ("", "sound_start", self.sound_start.clone()),
            ("", "sound_stop", self.sound_stop.clone()),
            ("يدوّر على نسخة جديدة مرة باليوم، والنسخة اللي ما تبي تحدّث لها", "updates", yes(self.updates).into()),
            ("", "skip_version", self.skip_version.clone()),
            (
                "حالة المايك والتسجيل فوق الشاشة، وفي أي زاوية (0 إلى 3)، ومن أي مستوى يخضر المايك (0 إلى 100)",
                "overlay",
                yes(self.overlay).into(),
            ),
            ("", "corner", self.corner.to_string()),
            ("", "voice_level", self.voice_level.to_string()),
            ("اللغة: ar أو en", "language", if self.english { "en" } else { "ar" }.into()),
            ("شكل النافذة", "light", yes(self.light).into()),
            ("لون البرنامج ولون خلفيته، مثل #ffb547. الخلفية - يعني العادية", "accent", format!("#{:06x}", self.accent)),
            ("", "back", self.back.map_or("-".into(), |c| format!("#{c:06x}"))),
        ]
        .iter()
        .map(|(note, key, value)| if note.is_empty() { format!("{key} = {value}\n") } else { format!("# {note}\n{key} = {value}\n") })
        .collect()
    }

    /// Frames per second for the screen at `index`.
    pub fn screen_fps(&self, index: usize) -> u32 {
        *self.fps.get(index).or(self.fps.last()).unwrap_or(&60)
    }

    /// Whether a running capture has to start again to follow these settings.
    pub fn same_capture(&self, o: &Config, index: usize) -> bool {
        let part = |c: &Config| {
            let folder = (!c.replay_ram).then(|| c.folder.clone());
            let mic = (c.mic, c.mic_device.clone(), c.mic_mode);
            // Programs change their group on the fly, but the number of tracks is fixed.
            (
                c.screen_fps(index),
                (c.quality, c.codec, c.card.clone()),
                c.height,
                c.cursor,
                mic,
                c.route.groups.len(),
                c.replay_ram,
                folder,
                c.layers_apart,
            )
        };
        part(self) == part(o)
    }

    fn parse(text: &str) -> Result<Config, String> {
        let mut c = Config::default();
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if !line.is_empty() && !line.starts_with('#') {
                c.set(line)?;
            }
        }
        Ok(c)
    }

    /// Applies one `key = value` line.
    pub fn set(&mut self, line: &str) -> Result<(), String> {
        let (k, v) = line.split_once('=').ok_or_else(|| line.to_string())?;
        let (k, v) = (k.trim(), v.trim());
        let bad = || format!("{k} = {v}");
        let number = |s: &str, min: u32, max: u32| s.trim().parse().ok().filter(|n| (min..=max).contains(n)).ok_or_else(bad);
        let list = |by: &[char]| v.split(by).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
        let keys = || v.split(',').map(|s| Key::parse(s.trim())).collect::<Option<_>>().ok_or_else(bad);
        let screens = || list(&[',']).iter().map(|s| number(s, 1, 24)).collect::<Result<Vec<_>, _>>();
        let yes = || match v {
            "yes" => Ok(true),
            "no" => Ok(false),
            _ => Err(bad()),
        };
        match k {
            // Explorer and thumbnails only accept backslashes.
            "folder" if Path::new(v).is_absolute() => self.folder = v.replace('/', "\\").into(),
            "replay" => {
                self.replay = match v {
                    "always" => Replay::Always,
                    "games" => Replay::Games,
                    "off" => Replay::Off,
                    _ => return Err(bad()),
                }
            }
            "replay_seconds" => self.replay_seconds = number(v, 15, 3600)?,
            "replay_screens" => self.replay_screens = screens()?,
            "replay_key" => self.replay_key = Key::parse(v).ok_or_else(bad)?,
            "replay_ram" => self.replay_ram = yes()?,
            "fps" if !v.is_empty() => self.fps = v.split(',').map(|s| number(s, 10, 240)).collect::<Result<_, _>>()?,
            "quality" => self.quality = number(v, 1, 100)?,
            "codec" => self.codec = Codec::ALL.iter().find(|c| c.1 == v).ok_or_else(bad)?.0,
            "card" => self.card = v.into(),
            "height" => self.height = number(v, 0, 4320)?,
            "cursor" => self.cursor = yes()?,
            "mic" => self.mic = yes()?,
            "mic_device" => self.mic_device = v.into(),
            "mic_volume" => self.mic_volume = number(v, 0, LOUDEST)?,
            "autostart" => self.autostart = yes()?,
            "mic_mode" => self.mic_mode = MicMode::ALL.iter().find(|m| m.1 == v).ok_or_else(bad)?.0,
            "hotkeys" => self.hotkeys = keys()?,
            "record_keys" => self.record_keys = keys()?,
            "groups" => self.route.groups = Route::read_groups(v).ok_or_else(bad)?,
            // Files from 1.7, which raised quiet programs by itself.
            "even" => {}
            "layers" => self.layers = studio::read(v).ok_or_else(bad)?,
            "layers_apart" => self.layers_apart = yes()?,
            "hidden" => self.hidden = list(&['|']),
            "skip" => self.route.skip = list(&['/']),
            // Files from before there were groups. The first version separated these with commas.
            "voice_apps" => {
                let new: Vec<_> = list(&['|', ',']).into_iter().filter(|a| self.route.group(a) == Some(0)).collect();
                self.route.groups.get_mut(1).ok_or_else(bad)?.apps.extend(new);
            }
            "games" => self.games = list(&['|']),
            // Files from before 1.3: a game no longer starts a recording.
            "game_record" | "game_screens" => {}
            "sounds" => self.sounds = yes()?,
            "sound_volume" => self.sound_volume = number(v, 0, 100)?,
            "notes" => self.notes = yes()?,
            "notes_record" => self.notes_record = yes()?,
            "note_look" => self.note_look = number(v, 0, 4)?,
            "note_place" => self.note_place = number(v, 0, 5)?,
            "sound_saved" => self.sound_saved = v.into(),
            "sound_start" => self.sound_start = v.into(),
            "sound_stop" => self.sound_stop = v.into(),
            // Files from 1.4.0, which had only these two.
            "trophy" => self.sound_saved = if yes()? { chime::TROPHY } else { chime::SOFT }.into(),
            "updates" => self.updates = yes()?,
            "skip_version" => self.skip_version = v.into(),
            "overlay" => self.overlay = yes()?,
            "corner" => self.corner = number(v, 0, 3)?,
            "voice_level" => self.voice_level = number(v, 0, 100)?,
            "language" => self.english = ["ar", "en"].iter().position(|l| *l == v).ok_or_else(bad)? == 1,
            "light" => self.light = yes()?,
            // Before 1.8 it was the number of a ready one.
            "accent" => self.accent = v.parse().ok().and_then(|i: usize| ACCENTS.get(i).copied()).or(colour(v)).ok_or_else(bad)?,
            "back" => self.back = if v == "-" { None } else { Some(colour(v).ok_or_else(bad)?) },
            _ => return Err(bad()),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        let d = Config::default();
        assert_eq!(Config::parse("").unwrap(), d);
        let c = Config::parse("\u{feff}fps=30\r\nhotkeys = f5\r\nvoice_apps = a.exe, b.exe").unwrap();
        assert_eq!((c.route.group("a.exe"), c.route.group("B.exe"), c.route.group("c.exe")), (Some(1), Some(1), Some(0)));
        assert_eq!((c.screen_fps(0), c.screen_fps(3), c.hotkeys, c.quality), (30, 30, vec![Key::f(5)], d.quality));
        assert_eq!([0, 1, 2].map(|i| d.screen_fps(i)), [60, 30, 30]);
        assert_eq!(["0", "4", "#0000ff"].map(|c| Config::parse(&format!("accent = {c}")).unwrap().accent), [ACCENTS[0], ACCENTS[4], 0xff]);
        assert_eq!(Config::parse("trophy = no").unwrap().sound_saved, chime::SOFT);
        for bad in [
            "groups =",
            "groups = a",
            "groups = : x.exe",
            "groups = a = x:",
            "groups = a = 5000:",
            "groups = a:|b:|c:|d:|e:|f:|g:",
            "fps = 0",
            "fps =",
            "fps = 60,",
            "quality = x",
            "hotkeys = F99",
            "nonsense",
            "mic = maybe",
            "folder = here",
            "replay = 1",
            "mic_mode = 5.1",
            "accent = 5",
            "accent = #12345",
            "back = #+12345",
            "back = red",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn survives_saving() {
        let mut c = Config::default();
        for line in [
            "games = لعبة, 2.exe | b.exe",
            "overlay = no",
            "corner = 3",
            "language = en",
            "fps = 120, 30, 60",
            "autostart = no",
            "folder = D:\\a b",
            "groups = لعبة: | صوت, 2 = 350: a b.exe / c,d.exe",
            "skip = x.exe / y.exe",
            "hidden = a b.exe | c.exe",
            "layers = 1;text;yes;0.5000;0.1000;0.0500;0;1;0;0.35;yes/0.50/90.0/0.2500/0.10/-/no;هلا%20والله",
            "layers_apart = yes",
            "mic_volume = 60",
            "note_look = 4",
            "note_place = 5",
            "notes_record = yes",
            "replay = games",
            "replay_key = ctrl+Alt+Num+",
            "replay_seconds = 90",
            "mic_device = مايك (USB)",
            "hotkeys = Shift+F10, Ctrl+K",
            "record_keys = none, Alt+F9",
            "mic_mode = left",
            "codec = hevc",
            "card = NVIDIA GeForce RTX 3070",
            "sound_volume = 0",
            "sound_saved = صوت 2",
            "sound_stop = trophy",
            "updates = no",
            "skip_version = 1.5.0",
            "accent = #0A00ff",
            "back = #102030",
        ] {
            c.set(line).unwrap();
        }
        assert_eq!(c.games, ["لعبة, 2.exe", "b.exe"]);
        assert_eq!(Config::parse(&c.to_text()).unwrap(), c);
    }

    #[test]
    fn programs_find_their_group() {
        let mut r = Route::default();
        assert_eq!(["discord.exe", "Spotify.exe", "game.exe", "Sound Manager.exe"].map(|a| r.group(a)), [Some(1), Some(2), Some(0), None]);
        r.put("Discord.exe", Some(0));
        r.put("game.exe", None);
        r.put("Voicemeeter8x64.exe", Some(2));
        r.put("Spotify.exe", None);
        r.put("spotify.exe", Some(3));
        assert_eq!(
            ["discord.exe", "Spotify.exe", "game.exe", "voicemeeter8x64.exe"].map(|a| r.group(a)),
            [Some(0), Some(3), None, Some(2)]
        );
        assert_eq!((r.skip.len(), r.groups[0].apps.len()), (1, 0));
        r.put("Voicemeeter8x64.exe", None);
        assert_eq!((r.group("voicemeeter8x64.exe"), r.skip.len()), (None, 1));
    }

    #[test]
    fn keys() {
        for good in ["F1", "F24", "Ctrl+Alt+F8", "Alt+Q", "Num0", "Num+", "Shift+Num-", "PageUp"] {
            assert_eq!(Key::parse(good).map(|k| k.to_string()).as_deref(), Some(good));
        }
        for bad in ["", "+", "F12", "Q", "Shift+5", "Win+F1", "Ctrl+", "F0"] {
            assert_eq!(Key::parse(bad), None, "{bad}");
        }
    }
}
