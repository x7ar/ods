//! The page about sounds: which program is recorded into which track, with everything that plays
//! right now to be moved around by hand.
use crate::config::{Group, MOST_GROUPS, MicMode, Route};
use crate::record::audio::{microphone, processes};
use crate::record::sessions::Sessions;
use crate::ui::gfx::*;
use crate::ui::pages::{CROSS, EDIT, MIC, PLUS, TRASH};
use crate::ui::pictures::Pic;
use crate::ui::watch::LOUD;
use crate::ui::*;
use std::time::Duration;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Threading::*;

/// A program that plays something, or did a moment ago.
pub struct Playing {
    pub exe: String,
    /// What it calls itself.
    name: String,
    path: PathBuf,
    meters: Vec<IAudioMeterInformation>,
}

pub struct Ear {
    sessions: Sessions,
    list: Vec<Playing>,
    voice: Option<IAudioMeterInformation>,
    looked: Instant,
}

/// The same as it is drawn.
#[derive(Clone)]
struct App {
    exe: String,
    name: String,
    path: PathBuf,
    loud: f32,
}

/// A program on its way to another group.
#[derive(Clone)]
pub struct Carry {
    exe: String,
    name: String,
    /// Where the mouse took it.
    from: (f32, f32),
    /// The mouse holds it. Otherwise it was clicked and waits for a click on its new group.
    held: bool,
    moving: bool,
}

/// The full path of a running program.
fn path_of(pid: u32) -> Option<PathBuf> {
    let (mut text, mut n) = ([0u16; 1024], 1024);
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let done = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(text.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        done.ok()?;
    }
    Some(String::from_utf16_lossy(&text[..n as usize]).into())
}

/// "Spotify" for "spotify.exe".
fn title(exe: &str) -> String {
    let name = exe.strip_suffix(".exe").or(exe.strip_suffix(".EXE")).unwrap_or(exe);
    name[..1.min(name.len())].to_uppercase() + name.get(1..).unwrap_or_default()
}

/// The name a program gives itself, such as "Microsoft Edge".
fn own_name(path: &Path) -> Option<String> {
    let path = HSTRING::from(path);
    unsafe {
        let mut info = vec![0u8; GetFileVersionInfoSizeW(&path, None) as usize];
        GetFileVersionInfoW(&path, None, info.len() as u32, info.as_mut_ptr() as _).ok()?;
        let (mut at, mut n) = (std::ptr::null_mut(), 0);
        VerQueryValueW(info.as_ptr() as _, w!("\\VarFileInfo\\Translation"), &mut at, &mut n).ok().ok()?;
        let [language, page] = *(at as *const [u16; 2]).as_ref().filter(|_| n >= 4)?;
        let key = HSTRING::from(format!("\\StringFileInfo\\{language:04x}{page:04x}\\FileDescription"));
        VerQueryValueW(info.as_ptr() as _, &key, &mut at, &mut n).ok().ok()?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(at as *const u16, n as usize));
        let text = text.split('\0').next()?.trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}

impl Ear {
    fn new(mic: &str) -> Option<Ear> {
        let mut e = Ear { sessions: Sessions::new(None).ok()?, list: vec![], voice: None, looked: Instant::now() };
        e.look(mic);
        Some(e)
    }

    fn look(&mut self, mic: &str) {
        self.looked = Instant::now();
        let all = processes();
        let mut list: Vec<Playing> = Vec::new();
        for (pid, s) in self.sessions.list() {
            let (Some(p), Ok(meter)) = (all.iter().find(|p| p.0 == pid && pid != std::process::id()), s.cast()) else { continue };
            match list.iter_mut().find(|l| l.exe.eq_ignore_ascii_case(&p.2)) {
                Some(l) => l.meters.push(meter),
                None => {
                    let known = self.list.iter().find(|l| l.exe == p.2).map(|l| (l.name.clone(), l.path.clone()));
                    let (name, path) = known.unwrap_or_else(|| {
                        let path = path_of(pid).unwrap_or_default();
                        (own_name(&path).unwrap_or_else(|| title(&p.2)), path)
                    });
                    list.push(Playing { exe: p.2.clone(), name, path, meters: vec![meter] });
                }
            }
        }
        list.sort_by_key(|p| p.exe.to_lowercase());
        self.list = list;
        self.voice = voice(mic);
    }
}

fn voice(mic: &str) -> Option<IAudioMeterInformation> {
    let id = microphone(mic).ok()?.get_id().ok()?;
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        all.GetDevice(&HSTRING::from(id)).ok()?.Activate(CLSCTX_ALL, None).ok()
    }
}

/// How loud it is, as wide as it should look.
fn level(meters: &[IAudioMeterInformation]) -> f32 {
    overlay::loudness(meters.iter().filter_map(|m| unsafe { m.GetPeakValue() }.ok()).fold(0.0, f32::max))
}

impl Ui {
    fn save_route(&mut self, change: impl FnOnce(&mut Route)) {
        change(&mut self.state.cfg.route);
        self.set("groups", self.state.cfg.route.groups_text());
        self.set("skip", self.state.cfg.route.skip.join(" / "));
    }

    pub fn sounds(&mut self, r: Rect) {
        if self.ear.as_ref().is_none_or(|e| e.looked.elapsed() > Duration::from_secs(1)) {
            let mic = self.state.cfg.mic_device.clone();
            match &mut self.ear {
                Some(e) => e.look(&mic),
                None => self.ear = Ear::new(&mic),
            }
        }
        self.scrolled("sounds", r, 1240.0, |u, col| {
            let (th, route) = (u.th, u.state.cfg.route.clone());
            u.label(col.top(42.0), "الأصوات", TITLE, th.text);
            let how = match &u.carry {
                Some(c) if !c.held => say!("اضغط الحين على المجموعة اللي تبي فيها {}.", "Now click the group you want {} in.", c.name),
                _ => "كل مجموعة تنحفظ بمسار لحالها. اسحب البرنامج للمجموعة اللي تبيها، أو اضغطه وبعدها اضغط المجموعة.".into(),
            };
            u.label(col.top(28.0), &how, BODY, th.muted);
            col.top(20.0);

            // Which programs are where: one list per group, then those that are left out.
            let count = route.groups.len();
            let mut lists: Vec<Vec<App>> = vec![vec![]; count + 1];
            for p in u.ear.iter().flat_map(|e| &e.list) {
                lists[route.group(&p.exe).unwrap_or(count)].push(App {
                    exe: p.exe.clone(),
                    name: p.name.clone(),
                    path: p.path.clone(),
                    loud: level(&p.meters),
                });
            }
            let gap = 16.0;
            let per_row = ((col.w + gap) / (236.0 + gap)).floor().clamp(1.0, 4.0) as usize;
            let w = (col.w - gap * (per_row - 1) as f32) / per_row as f32;
            let cards: Vec<Option<usize>> = (0..=count).map(Some).chain((count < MOST_GROUPS).then_some(None)).collect();
            let mut inside = false;
            for line in cards.chunks(per_row) {
                let most = line.iter().flatten().map(|i| lists[*i].len()).max().unwrap_or(0).max(1);
                let mut row = col.top(152.0 + most as f32 * 48.0);
                col.top(gap);
                for card in line {
                    let cell = row.right(w);
                    row.right(gap);
                    inside |= cell.has(u.input.x, u.input.y);
                    match card {
                        Some(i) => u.group_card(cell, *i, &route, &lists[*i]),
                        None => u.new_group(cell, &route),
                    }
                }
            }
            if u.input.pressed && !inside {
                u.carry = None;
            }
            u.microphone(col);
        });
        self.carried();
        // The meters move by themselves, quickly only while somebody looks at them.
        let pause = if unsafe { GetForegroundWindow() } == self.hwnd { 45 } else { 400 };
        unsafe { SetTimer(Some(self.hwnd), 3, pause, None) };
    }

    /// The programs of one group. The number after the last group stands for those left out.
    fn group_card(&mut self, r: Rect, i: usize, route: &Route, apps: &[App]) {
        let th = self.th;
        let group = route.groups.get(i);
        let to = group.map(|_| i);
        let color = group.map_or(th.muted, |_| th.track(i, false));
        let over = r.has(self.input.x, self.input.y);
        let aimed = over && self.carry.as_ref().is_some_and(|c| c.moving || !c.held);
        let t = self.ease(id("group", i), aimed as u8 as f32);
        self.card(r);
        if t > 0.0 {
            self.g().fill(r, 18.0, fade(color, 0.13 * t));
            self.g().frame(r, 18.0, 2.0, fade(color, t));
        }
        if let Some(exe) = self.dropped(id("into", i), r) {
            self.save_route(|r| r.put(&exe, to));
        }

        let mut c = r.pad(16.0, 14.0);
        let mut head = c.top(34.0);
        let loud = apps.iter().map(|a| a.loud).fold(0.0, f32::max);
        let dot = head.right(20.0);
        let (x, y) = (dot.x + 11.0, dot.y + 17.0);
        if group.is_some() {
            let swell = self.follow(id("swell", i), loud);
            self.g().circle(x, y, 6.0 + swell * 7.0, fade(color, 0.28));
        }
        self.g().circle(x, y, 6.0, color);
        head.right(8.0);
        if let Some(g) = group {
            if self.naming == Some(i) {
                self.g().fill(head, 9.0, th.field);
                self.g().frame(head, 9.0, 1.5, color);
                let (text, done) = self.typing(id("name", i), head.pad(8.0, 6.0), &g.name, 15.0, false);
                let text = text.map(|t| t.replace([':', '|', '/', '='], "").trim().to_string());
                if let Some(t) = text.filter(|t| !t.is_empty() && *t != g.name) {
                    self.save_route(|r| r.groups[i].name = t);
                }
                if done {
                    self.naming = None;
                }
            } else {
                if i > 0 && self.button(id("no-group", i), head.left(32.0).middle(32.0, 32.0), Some(TRASH), "", Look::Quiet) {
                    self.save_route(|r| _ = r.groups.remove(i));
                    self.toast("انحذفت المجموعة، وبرامجها رجعت للمجموعة الأولى. آخر الدقايق يبدأ من جديد.");
                }
                if self.button(id("rename", i), head.left(32.0).middle(32.0, 32.0), Some(EDIT), "", Look::Quiet) {
                    (self.naming, self.type_now) = (Some(i), true);
                }
                self.label(head, &g.name, HEAD, th.text);
            }
        } else {
            self.label(head, "ما ينسجل", HEAD, th.text);
        }
        c.top(8.0);

        let foot = c.bottom(26.0);
        let mut row = c.bottom(36.0);
        if let Some(g) = group {
            self.g().icon(row.right(20.0), LOUD, 14.0, th.muted);
            self.g().text(row.left(46.0), &format!("{}%", g.volume), font(13.0).bold(), Side::Left, th.text);
            self.tint = Some(color);
            let moved = self.volume(id("group-volume", i), row.pad(9.0, 0.0), g.volume as f32 / 100.0);
            self.tint = None;
            if let Some((v, done)) = moved {
                self.state.cfg.route.groups[i].volume = (v * 100.0).round() as u32;
                self.again = true;
                if done {
                    self.save_route(|_| {});
                }
            }
        }
        for (k, app) in apps.iter().enumerate() {
            let exe = &app.exe;
            let row = c.top(48.0).pad(0.0, 3.0);
            let key = id(exe, k);
            let mine = self.carry.as_ref().is_some_and(|c| c.exe == *exe);
            let h = if self.carry.as_ref().is_some_and(|c| !c.held) { Hit::default() } else { self.hit(key, row) };
            if h.held && self.input.pressed {
                self.carry =
                    Some(Carry { exe: exe.clone(), name: app.name.clone(), from: (self.input.x, self.input.y), held: true, moving: false });
            } else if h.clicked && !self.carry.as_ref().is_some_and(|c| c.moving) {
                self.carry = Some(Carry { exe: exe.clone(), name: app.name.clone(), from: (0.0, 0.0), held: false, moving: false });
            }
            if !(mine && self.carry.as_ref().is_some_and(|c| c.moving)) {
                let t = self.ease(key, h.hover as u8 as f32);
                self.program(row, app, color, blend(th.raised, th.line, t));
                if mine {
                    self.g().frame(row, 12.0, 2.0, th.text);
                }
            }
        }
        let away = |list: &[String]| {
            let gone = |a: &&String| !apps.iter().any(|p| p.exe.eq_ignore_ascii_case(a));
            list.iter().filter(gone).map(|a| title(a)).collect::<Vec<_>>().join(if crate::lang::english() { ", " } else { "، " })
        };
        let note = match group {
            Some(g) if !away(&g.apps).is_empty() => say!("ومعها: {}", "Also: {}", away(&g.apps)),
            Some(_) if i == 0 => "وأي برنامج ما حددت له مجموعة".into(),
            Some(_) if apps.is_empty() => "اسحب لها برنامج".into(),
            None if apps.is_empty() => "برامج المكسر اللي تعيد صوت غيرها، وأي برنامج تحطه".into(),
            None => "عشان ما ينعاد الصوت أو يختلط".into(),
            _ => String::new(),
        };
        self.label(foot, &note, font(12.5), th.muted);
    }

    /// A program with its sign and how loud it is.
    fn program(&mut self, r: Rect, app: &App, color: Color, back: Color) {
        self.g().fill(r, 12.0, back);
        let mut line = r.pad(10.0, 0.0);
        let sign = line.right(24.0).middle(24.0, 24.0);
        if let Some(b) = self.pics.get(&Pic::App(app.path.clone())).0 {
            self.g().stretch(sign, &b, 1.0);
        }
        line.right(10.0);
        let bar = line.left(44.0).middle(44.0, 5.0);
        line.left(8.0);
        self.g().fill(bar, 2.5, self.th.line);
        let shown = self.follow(id(&app.exe, 77), app.loud);
        if shown > 0.02 {
            let mut bar = bar;
            self.g().fill(bar.right(bar.w * shown), 2.5, color);
        }
        self.label(line, &app.name, font(14.0).bold(), self.th.text);
    }

    /// The program under the mouse while it is dragged.
    fn carried(&mut self) {
        let Some(mut c) = self.carry.clone().filter(|c| c.held) else { return };
        let (x, y) = (self.input.x, self.input.y);
        c.moving |= (x - c.from.0).hypot(y - c.from.1) > 6.0;
        if c.moving {
            let found = self.ear.iter().flat_map(|e| &e.list).find(|p| p.exe == c.exe);
            let path = found.map(|p| p.path.clone()).unwrap_or_default();
            let app = App { exe: c.exe.clone(), name: c.name.clone(), path, loud: 0.0 };
            let r = Rect::new(x - 180.0, y - 21.0, 210.0, 42.0);
            self.g().fill(r, 12.0, self.th.field);
            self.program(r, &app, self.th.muted, self.th.raised);
            self.g().frame(r, 12.0, 1.5, self.th.text);
            self.cursor = IDC_SIZEALL;
        }
        self.carry = (!self.input.released).then_some(c);
        self.again |= self.input.released;
    }

    /// The program that was just put into this box: let go over it, or clicked before this box was.
    fn dropped(&mut self, id: u64, r: Rect) -> Option<String> {
        let c = self.carry.clone()?;
        let here = if c.held { c.moving && self.input.released && r.has(self.input.x, self.input.y) } else { self.hit(id, r).clicked };
        here.then(|| self.carry.take()).flatten().map(|c| c.exe)
    }

    fn new_group(&mut self, r: Rect, route: &Route) {
        let th = self.th;
        let first = self.dropped(id("into", 99), r);
        let h = self.hit(id("new-group", 0), r);
        let aimed = h.hover || (self.carry.is_some() && r.has(self.input.x, self.input.y));
        let t = self.ease(id("new-group", 0), aimed as u8 as f32);
        self.g().fill(r, 18.0, fade(th.panel, t));
        self.g().frame(r, 18.0, 1.5, blend(th.line, th.muted, t));
        let mut c = r.middle(r.w, 66.0);
        self.g().icon(c.top(36.0), PLUS, 20.0, blend(th.muted, th.text, t));
        self.g().text(c, "مجموعة جديدة", font(14.5).bold(), Side::Center, blend(th.muted, th.text, t));
        if h.clicked || first.is_some() {
            let free = |n: &String| !route.groups.iter().any(|g| g.name == *n);
            let name = (1..)
                .map(|n| if n == 1 { crate::lang::tr("مجموعة جديدة").into() } else { say!("مجموعة {n}", "Group {n}") })
                .find(free)
                .unwrap();
            self.save_route(|r| {
                r.groups.push(Group { name, apps: vec![], volume: 100 });
                if let Some(exe) = first {
                    r.put(&exe, Some(r.groups.len() - 1));
                }
            });
            (self.naming, self.type_now) = (Some(route.groups.len()), true);
            self.toast("انضافت مجموعة بمسار جديد. آخر الدقايق يبدأ من جديد.");
        }
    }

    fn microphone(&mut self, col: &mut Rect) {
        let (th, cfg) = (self.th, self.state.cfg.clone());
        let mics = self.state.mics.clone();
        let open = self.open == id("mic_list", 0) && cfg.mic;
        let list = if open { 16.0 + 40.0 * (mics.len() + 1) as f32 } else { 0.0 };
        let card = col.top(74.0 + if cfg.mic { 198.0 } else { 0.0 } + list);
        self.card(card);
        let mut c = card.pad(20.0, 0.0);
        let mut head = c.top(74.0);
        let color = th.track(0, true);
        let loud = self.ear.as_ref().and_then(|e| e.voice.clone()).filter(|_| cfg.mic).map_or(0.0, |v| level(&[v]));
        let swell = self.follow(id("swell", 99), loud);
        let sign = head.right(40.0).middle(40.0, 40.0);
        self.g().circle(sign.x + 20.0, sign.y + 20.0, 17.0 + swell * 8.0, fade(color, 0.22));
        self.g().icon(sign, MIC, 18.0, color);
        head.right(12.0);
        if self.toggle(id("mic", 0), head.left(46.0), cfg.mic) {
            self.set("mic", if cfg.mic { "no" } else { "yes" });
        }
        let mut words = head.middle(head.w, 48.0);
        self.label(words.top(26.0), "المايك", HEAD, th.text);
        self.label(words, "صوتك بمسار لحاله، تقدر تكتمه أو تنقّيه بالمحرر.", SMALL, th.muted);
        if !cfg.mic {
            return;
        }
        let note = match cfg.mic_mode {
            MicMode::Mono => "صوتك بالأذنين سوا، حتى لو المايك يعطي جهة وحدة.",
            MicMode::Stereo => "يمين ويسار مثل ما يجي من المايك.",
            MicMode::Left => "ياخذ القناة اليسار بس، ويحطها بالأذنين.",
            MicMode::Right => "ياخذ القناة اليمين بس، ويحطها بالأذنين.",
        };
        let mut row = self.row(&mut c, "وضع المايك", note);
        let at = MicMode::ALL.iter().position(|m| m.0 == cfg.mic_mode);
        if let Some(i) = self.choice(id("mic_mode", 0), row.left(340.0), &["Mono", "Stereo", "يسار", "يمين"], at) {
            self.set("mic_mode", MicMode::ALL[i].1);
        }
        let mut row = self.row(&mut c, "مستوى المايك", "100% يعني مثل ما هو. نزّله إذا صوتك يغطي على البرامج.");
        self.g().text(row.left(46.0), &format!("{}%", cfg.mic_volume), font(15.0).heavy(), Side::Left, th.text);
        if let Some((v, done)) = self.volume(id("mic-volume", 0), row.left(285.0), cfg.mic_volume as f32 / 100.0) {
            let v = (v * 100.0).round() as u32;
            self.state.cfg.mic_volume = v;
            self.again = true;
            if done {
                self.set("mic_volume", v);
            }
        }
        let mut row = self.row(&mut c, "أي مايك", "");
        let same = "نفس مايك ويندوز";
        let name = if cfg.mic_device.is_empty() { same } else { &cfg.mic_device };
        if self.button(id("mic_list", 0), row.left(340.0), open.then_some(CROSS), name, Look::Plain) {
            self.open = if open { 0 } else { id("mic_list", 0) };
        }
        if !open {
            return;
        }
        c.top(4.0);
        for (i, m) in [String::new()].iter().chain(&mics).enumerate() {
            let row = c.top(40.0);
            let h = self.hit(id("mic", i + 1), row);
            if h.hover {
                self.g().fill(row, 10.0, th.raised);
            }
            let mine = *m == cfg.mic_device;
            let mut line = row.pad(14.0, 0.0);
            if mine {
                self.g().circle(line.right(8.0).x + 4.0, row.y + 20.0, 4.0, color);
                line.right(10.0);
            }
            self.label(line, if m.is_empty() { same } else { m }, if mine { BODY.bold() } else { BODY }, th.text);
            if h.clicked {
                self.open = 0;
                self.set("mic_device", m);
            }
        }
    }
}
