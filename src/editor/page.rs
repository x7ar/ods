//! The editor page. Times are seconds of the recording, which is never changed: an edit is a list
//! of parts (kept or not), texts and track volumes, and exporting makes a new file.
use crate::editor::export::{self, Job, PEAKS};
use crate::editor::player::{Player, Sound};
use crate::lang::tr;
use crate::record::mp4::Info;
use crate::studio::paint::Painter;
use crate::studio::tape::Tape;
use crate::studio::{self, Kind as Sort, Layer};
use crate::ui::gfx::*;
use crate::ui::pages::{CROSS, FOLDER, PLAY, TRASH};
use crate::ui::pictures::{Pixels, halo};
use crate::ui::studio::{face, title};
use crate::ui::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const INKS: [u32; 6] = [0xffffff, 0xffd84d, 0xff6b6b, 0x5cc8a0, 0x6db3ff, 0x111418];
const PAUSE: char = '\u{e769}';
const LOUD: char = '\u{e767}';
const MUTE: char = '\u{e74f}';
const CUT: char = '\u{e8c6}';
const LETTERS: char = '\u{e8d2}';
const BACK: char = '\u{e72a}';
const UNDO: char = '\u{e7a7}';
const REDO: char = '\u{e7a6}';
const SHARE: char = '\u{e72d}';
const FROM: char = '\u{e892}';
const UNTIL: char = '\u{e893}';
const BACKWARD: char = '\u{eb9e}';
const FORWARD: char = '\u{eb9d}';
const PHONES: char = '\u{e7f6}';
const PHONE: char = '\u{e8ea}';
const CHAT: char = '\u{e8bd}';
/// The small print that names a key.
const KEYS: Font = font(11.5).bold();
const ZOOM: char = '\u{e71e}';
const LAYERS: char = '\u{e81e}';
/// More than anybody arranges, and few enough to draw for every picture.
const MOST_LAYERS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    a: f64,
    b: f64,
    off: bool,
}

/// A text on the picture. Place and size are fractions of the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub text: String,
    x: f32,
    y: f32,
    size: f32,
    ink: usize,
    back: bool,
    pub a: f64,
    pub b: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Track {
    volume: f32,
    mute: bool,
    clean: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Edit {
    parts: Vec<Part>,
    texts: Vec<Text>,
    tracks: Vec<Track>,
    /// Only an upright part of the picture is exported: where it is, from 0 (left) to 1.
    tall: Option<f32>,
    /// What was arranged in the studio when this was recorded, changed here without changing it there.
    // shortcut: they are there from the first to the last second; give them times like texts if that
    // is not enough.
    layers: Vec<Layer>,
}

impl Text {
    pub fn new(a: f64, b: f64) -> Text {
        Text { text: tr("اكتب هنا").into(), x: 0.5, y: 0.82, size: 0.07, ink: 0, back: false, a, b }
    }

    /// Draws on a picture that fills `area` and returns the text's box. Preview and export both use it.
    pub fn draw(&self, c: &Canvas, area: Rect) -> Rect {
        let px = self.size * area.h;
        let f = font(px).heavy();
        let (w, h) = c.measure(&self.text, f, 1e5);
        let at = Rect::new(area.x + self.x * area.w, area.y + self.y * area.h, 0.0, 0.0);
        let (words, all) = (at.middle(w + 2.0, h), at.middle(w + px * 0.7, h + px * 0.2));
        let ink = rgb(INKS[self.ink]);
        let other = rgb(if self.ink == 5 { 0xffffff } else { 0 });
        if self.back {
            c.fill(all, px * 0.25, fade(other, 0.72));
        }
        let Ok(l) = c.layout(&self.text, f, Side::Center, words.w, words.h) else { return all };
        if !self.back {
            for i in 0..16 {
                let (sin, cos) = (i as f32 * std::f32::consts::TAU / 16.0).sin_cos();
                c.place(&l, words.x + cos * px * 0.07, words.y + sin * px * 0.07, other);
            }
        }
        c.place(&l, words.x, words.y, ink);
        all
    }
}

impl Edit {
    fn fresh(info: &Info, tracks: usize, layers: Vec<Layer>) -> Edit {
        let track = Track { volume: 1.0, mute: false, clean: false };
        let parts = vec![Part { a: 0.0, b: info.seconds, off: false }];
        Edit { parts, texts: vec![], tracks: vec![track; tracks], tall: None, layers }
    }

    fn write(&self) -> String {
        let parts: Vec<_> = self.parts.iter().map(|p| json!([p.a, p.b, p.off])).collect();
        let texts: Vec<_> = self.texts.iter().map(|t| json!([t.text, t.x, t.y, t.size, t.ink, t.back, t.a, t.b])).collect();
        let tracks: Vec<_> = self.tracks.iter().map(|t| json!([t.volume, t.mute, t.clean])).collect();
        json!({ "parts": parts, "texts": texts, "tracks": tracks, "tall": self.tall, "layers": studio::write(&self.layers) }).to_string()
    }

    /// Reads a stored edit, if it fits a recording like this one.
    fn read(text: &str, fresh: &Edit) -> Option<Edit> {
        let v: Value = serde_json::from_str(text).ok()?;
        let n = |v: &Value| v.as_f64().filter(|n| n.is_finite());
        let part = |p: &Value| Some(Part { a: n(&p[0])?, b: n(&p[1])?, off: p[2].as_bool()? });
        let track = |t: &Value| Some(Track { volume: n(&t[0])?.clamp(0.0, 10.0) as f32, mute: t[1].as_bool()?, clean: t[2].as_bool()? });
        let text = |t: &Value| {
            let at = |i: usize, low: f64, high: f64| Some(n(&t[i])?.clamp(low, high));
            let (x, y, size) = (at(1, 0.0, 1.0)? as f32, at(2, 0.0, 1.0)? as f32, at(3, 0.03, 0.25)? as f32);
            let ink = (t[4].as_u64()? as usize).min(INKS.len() - 1);
            Some(Text { text: t[0].as_str()?.into(), x, y, size, ink, back: t[5].as_bool()?, a: n(&t[6])?, b: n(&t[7])? })
        };
        let edit = Edit {
            parts: v["parts"].as_array()?.iter().map(part).collect::<Option<_>>()?,
            texts: v["texts"].as_array()?.iter().map(text).collect::<Option<_>>()?,
            tracks: v["tracks"].as_array()?.iter().map(track).collect::<Option<_>>()?,
            tall: n(&v["tall"]).map(|x| x.clamp(0.0, 1.0) as f32),
            // Edits from before 1.7 say nothing about them.
            layers: match v["layers"].as_str() {
                Some(l) => studio::read(l)?.into_iter().filter(Layer::apart).take(MOST_LAYERS).collect(),
                None => fresh.layers.clone(),
            },
        };
        let whole =
            |p: &[Part]| p.first().is_some_and(|f| f.a == 0.0) && p.windows(2).all(|w| w[0].b == w[1].a) && p.iter().all(|p| p.b > p.a);
        let end = |e: &Edit| e.parts.last().map_or(0.0, |p| p.b);
        let fits = whole(&edit.parts) && (end(&edit) - end(fresh)).abs() < 0.01 && edit.tracks.len() == fresh.tracks.len();
        (fits && edit.texts.iter().all(|t| t.b > t.a && t.a >= 0.0)).then_some(edit)
    }

    /// Kept stretches of the recording, with neighbours joined.
    /// What was last done to this clip.
    fn load(name: &str, fresh: &Edit) -> Edit {
        std::fs::read_to_string(notes_file(name)).ok().and_then(|t| Edit::read(&t, fresh)).unwrap_or(fresh.clone())
    }

    fn kept(&self) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = vec![];
        for p in self.parts.iter().filter(|p| !p.off) {
            match out.last_mut() {
                Some(last) if (last.1 - p.a).abs() < 1e-6 => last.1 = p.b,
                _ => out.push((p.a, p.b)),
            }
        }
        out
    }

    /// Splits the part around `t`, unless an edge is right there already.
    fn split(&mut self, t: f64) -> bool {
        let Some(i) = self.parts.iter().position(|p| t > p.a + 0.05 && t < p.b - 0.05) else { return false };
        let p = self.parts[i];
        self.parts.splice(i..=i, [Part { b: t, ..p }, Part { a: t, ..p }]);
        true
    }

    /// Moves the beginning of what is kept to `t`, or its end; either way. Returns where it is now.
    fn end_at(&mut self, t: f64, first: bool) -> f64 {
        let kept = self.kept();
        let (Some(a), Some(b)) = (kept.first().map(|k| k.0), kept.last().map(|k| k.1)) else { return t };
        let all = self.parts.last().map_or(b, |p| p.b);
        let old = if first { a } else { b };
        let t = if first { t.min(b - 0.2).max(0.0) } else { t.max(a + 0.2).min(all) };
        let (low, high) = (t.min(old), t.max(old));
        // Close to an edge that is there already, that edge will do.
        let near = |p: &[Part]| p.iter().flat_map(|p| [p.a, p.b]).find(|e| (e - t).abs() < 0.051);
        let t = near(&self.parts).unwrap_or(t);
        self.split(t);
        let off = (t > old) == first;
        for p in &mut self.parts {
            if p.a >= low - 0.06 && p.b <= high + 0.06 {
                p.off = off;
            }
        }
        // What came back belongs to its neighbour again.
        if let Some(i) = (1..self.parts.len()).find(|i| self.parts[*i].a == old && self.parts[*i].off == self.parts[*i - 1].off) {
            self.parts[i - 1].b = self.parts[i].b;
            self.parts.remove(i);
        }
        t
    }

    /// Drops everything before `t` (or after it). False if nothing would be left.
    fn trim(&mut self, t: f64, before: bool) -> bool {
        self.split(t);
        for p in &mut self.parts {
            p.off |= if before { p.b <= t + 0.06 } else { p.a >= t - 0.06 };
        }
        !self.kept().is_empty()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Clean {
    No,
    Busy,
    Ready,
}

enum Export {
    No,
    Running(f32),
    /// The new file, and whether it is on the clipboard.
    Done(String, bool),
}

/// Where a drag began: the mouse, and the two values it moves.
#[derive(Clone, Copy, Default)]
struct Grab {
    x: f32,
    y: f32,
    a: f64,
    b: f64,
}

/// Small pictures from all along the recording.
#[derive(Default)]
struct Film {
    /// Seconds from one to the next.
    step: f64,
    frames: Vec<(ID2D1Bitmap, Pixels)>,
    /// Which one throws its light on the window, that light, and the one before it.
    lit: Option<usize>,
    light: Option<ID2D1Bitmap>,
    before: Option<ID2D1Bitmap>,
}

pub struct Editor {
    name: String,
    file: PathBuf,
    dir: PathBuf,
    info: Info,
    /// Of the sound tracks.
    names: Vec<String>,
    /// The sound stream that is the first track: the very first is a mix of the others.
    first: usize,
    player: Player,
    edit: Edit,
    saved: Edit,
    fresh: Edit,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    part: Option<usize>,
    text: Option<usize>,
    layer: Option<usize>,
    /// The list of layers is open.
    panel: bool,
    tape: Arc<Tape>,
    painter: Option<Painter>,
    zoom: f32,
    /// The time at the left end of the strip.
    left: f64,
    peaks: Vec<Vec<u8>>,
    clean: Vec<Clean>,
    grab: Grab,
    export: Export,
    film: Film,
    /// The only track that is heard here; exporting does not care.
    solo: Option<usize>,
    /// How much closer the keyboard asked to look at the strip.
    closer: f32,
    /// While this exists somebody needs the pictures for the film.
    open: Arc<()>,
}

/// The layers of a clip as they were last arranged.
pub fn arranged(name: &str, info: &Info, tape: &Tape) -> Vec<Layer> {
    if tape.layers.is_empty() {
        return vec![];
    }
    Edit::load(name, &Edit::fresh(info, track_names(&info.sounds).len(), tape.layers.clone())).layers
}

/// Where the edit of a recording is kept until the recording is deleted.
pub fn notes_file(name: &str) -> PathBuf {
    crate::beside_program("edits").join(format!("{name}.json"))
}

/// Enough pictures for a close look, but never more than a few hundred.
fn film_step(seconds: f64) -> f64 {
    (seconds / 240.0).max(0.5)
}

/// The part of a picture that a phone held upright shows; `at` is as in `Edit::tall`.
fn upright(all: Rect, at: f32) -> Rect {
    let w = (all.h * 9.0 / 16.0).min(all.w);
    let h = (w * 16.0 / 9.0).min(all.h);
    Rect::new(all.x + (all.w - w) * at, all.y + (all.h - h) / 2.0, w, h)
}

/// How many seconds the strip shows at once. Closest, one second is 80 wide.
fn visible(all: f64, w: f32, zoom: f32) -> f64 {
    all / (all * 80.0 / w as f64).max(1.0).powf(zoom as f64)
}

fn stamp(t: f64) -> String {
    let tenths = (t * 10.0 + 1e-6) as i64;
    format!("{}.{}", crate::ui::pages::clock(tenths / 10), tenths % 10)
}

impl Editor {
    fn sound(&self, i: usize) -> Sound {
        if self.edit.tracks[i].clean && self.clean[i] == Clean::Ready {
            (self.dir.join(format!("clean{i}.m4a")), 0)
        } else {
            (self.file.clone(), self.first + i)
        }
    }

    pub fn pause(&mut self) {
        self.player.pause();
    }

    fn seek(&self, t: f64) {
        self.player.seek(t.clamp(0.0, (self.info.seconds - 0.01).max(0.0)));
    }

    fn volumes(&self) {
        self.player.volumes((0..self.edit.tracks.len()).map(|i| self.heard(i)).collect());
    }

    /// How loud a track is played here.
    fn heard(&self, i: usize) -> f32 {
        let t = &self.edit.tracks[i];
        match self.solo {
            Some(s) if s == i => t.volume,
            None if !t.mute => t.volume,
            _ => 0.0,
        }
    }

    /// Whether this track is the microphone.
    fn voice(&self, i: usize) -> bool {
        i > 0 && i + 1 == self.names.len()
    }

    /// Brings the player in line with the edit. Tracks that changed their source are opened anew.
    fn apply(&mut self, before: &Edit) {
        self.player.parts(self.edit.kept());
        self.volumes();
        for i in 0..self.edit.tracks.len() {
            let clean = self.edit.tracks[i].clean;
            if clean && self.clean[i] == Clean::No {
                self.clean[i] = Clean::Busy;
                export::clean(self.dir.clone(), (self.file.clone(), self.first + i), i);
            } else if clean != before.tracks[i].clean && self.clean[i] == Clean::Ready {
                self.player.sound(i, self.sound(i));
            }
        }
    }

    /// Keeps a change: remembers the step for undo and stores the edit.
    fn commit(&mut self) {
        if self.edit != self.saved {
            let old = std::mem::replace(&mut self.saved, self.edit.clone());
            self.apply(&old);
            self.undo.push(old);
            self.redo.clear();
            self.store();
        }
    }

    fn store(&self) {
        let file = notes_file(&self.name);
        let done = if self.edit == self.fresh {
            std::fs::remove_file(&file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
        } else {
            std::fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).and_then(|_| std::fs::write(&file, self.edit.write()))
        };
        if let Err(e) = done {
            crate::log(&format!("{}: {e}", file.display()));
        }
    }

    fn restore(&mut self, edit: Edit) {
        let old = std::mem::replace(&mut self.saved, edit.clone());
        self.edit = edit;
        (self.part, self.text, self.layer) = (None, None, None);
        self.apply(&old);
        self.store();
    }
}

/// What the tracks are called, without the mix that comes first if there are several.
fn track_names(sounds: &[String]) -> Vec<String> {
    let list = &sounds[usize::from(sounds.len() > 1)..];
    // Other programs give every track the same name. So did this one, which then always had three.
    let named = list.iter().all(|n| !n.is_empty() && n != "SoundHandler") && list.iter().any(|n| *n != list[0]);
    match list.len() {
        _ if named => list.to_vec(),
        3 => ["اللعبة والنظام", "المكالمة", "المايك"].map(|n| tr(n).to_string()).to_vec(),
        1 => vec![tr("الصوت").into()],
        n => (1..=n).map(|i| say!("الصوت {i}", "Sound {i}")).collect(),
    }
}

impl Ui {
    pub fn open_editor(&mut self, name: &str) {
        if export::busy() {
            return self.toast("فيه فيديو يتصدّر الحين. انتظره يخلص.");
        }
        let Some(file) = recording(&self.state.cfg.folder, name) else { return self.toast("التسجيل مو موجود.") };
        self.editor = None;
        export::tidy();
        let ready = crate::record::mp4::info(&file).filter(|i| i.width > 0).ok_or(tr("الملف مو فيديو أعرفه").to_string());
        let (info, dir) = match ready.and_then(|i| Ok((i, export::new_dir()?))) {
            Ok(r) => r,
            Err(e) => {
                crate::log(&format!("edit {}: {e}", file.display()));
                return self.toast(say!("ما قدرت أفتح هذا التسجيل: {e}", "This recording did not open: {e}"));
            }
        };
        let first = usize::from(info.sounds.len() > 1);
        let names = track_names(&info.sounds);
        let tracks = names.len();
        let sounds: Vec<Sound> = (0..tracks).map(|i| (file.clone(), first + i)).collect();
        for (i, s) in sounds.iter().cloned().enumerate() {
            let dir = dir.clone();
            export::peaks(s, info.seconds, move |p| {
                let dir = dir.clone();
                later(move |u| {
                    if let Some(e) = u.editor.as_mut().filter(|e| e.dir == dir) {
                        e.peaks[i] = p;
                    }
                });
            });
        }
        let tape = Tape::load(&file).unwrap_or_default();
        let fresh = Edit::fresh(&info, tracks, tape.layers.clone());
        let edit = Edit::load(name, &fresh);
        let seconds = info.seconds;
        let mut e = Editor {
            name: name.into(),
            player: Player::new(&file, sounds, &self.s.device, self.hwnd),
            file,
            dir,
            info,
            names,
            first,
            saved: edit.clone(),
            edit,
            fresh: fresh.clone(),
            undo: vec![],
            redo: vec![],
            part: None,
            text: None,
            layer: None,
            panel: false,
            tape,
            painter: Painter::new(&self.s.device, &self.s.context).ok(),
            zoom: 0.0,
            left: 0.0,
            peaks: vec![vec![]; tracks],
            clean: vec![Clean::No; tracks],
            grab: Grab::default(),
            export: Export::No,
            film: Film { step: film_step(seconds), ..Film::default() },
            solo: None,
            closer: 0.0,
            open: Arc::default(),
        };
        export::frames(e.file.clone(), e.dir.clone(), e.film.step, Arc::downgrade(&e.open), {
            let dir = e.dir.clone();
            move |f| {
                let dir = dir.clone();
                later(move |u| {
                    let made = u.s.canvas.bitmap(f.0, f.1, &f.2);
                    if let (Some(e), Ok(b)) = (u.editor.as_mut().filter(|e| e.dir == dir), made) {
                        e.film.frames.push((b, f));
                    }
                });
            }
        });
        e.apply(&fresh);
        if let Some(p) = e.edit.kept().first() {
            e.seek(p.0);
        }
        self.editor = Some(e);
        self.page = Page::Editor;
        self.again = true;
    }

    pub fn cleaned(&mut self, dir: &Path, i: usize, error: Option<String>) {
        let Some(e) = self.editor.as_mut().filter(|e| e.dir == dir) else { return };
        if let Some(error) = error {
            e.clean[i] = Clean::No;
            e.edit.tracks[i].clean = false;
            e.commit();
            return self.toast(say!("ما قدرت أنقّي الصوت: {error}", "The sound could not be cleaned: {error}"));
        }
        e.clean[i] = Clean::Ready;
        e.player.sound(i, e.sound(i));
    }

    pub fn exporting(&mut self, part: f32) {
        if let Some(Export::Running(p)) = self.editor.as_mut().map(|e| &mut e.export) {
            *p = part;
        }
    }

    /// `small` is one made to be sent in a chat.
    pub fn exported(&mut self, result: std::result::Result<String, Option<String>>, small: bool) {
        self.send("refresh");
        let Some(e) = &mut self.editor else { return };
        e.export = Export::No;
        match result {
            Ok(name) => {
                let copied =
                    small && copy_files(&[e.file.with_file_name(&name)]).inspect_err(|e| crate::log(&format!("copy: {e}"))).is_ok();
                e.export = Export::Done(name, copied);
            }
            Err(Some(error)) => self.toast(say!("ما كمل التصدير: {error}", "The export did not finish: {error}")),
            Err(None) => {}
        }
    }

    // ---- What the buttons do ----

    fn play(&mut self, e: &mut Editor) {
        let parts = e.edit.kept();
        let Some(end) = parts.last() else {
            return self.toast("كل المقاطع محذوفة. رجّع مقطع واحد على الأقل.");
        };
        if e.player.playing() {
            return e.player.pause();
        }
        if e.player.time() >= end.1 - 0.05 {
            e.seek(parts[0].0);
        }
        e.player.play();
    }

    fn split_here(&mut self, e: &mut Editor) {
        let t = e.player.time();
        if !e.edit.split(t) {
            return self.toast("حرّك المؤشر لنص المقطع، وبعدها قسّم.");
        }
        (e.part, e.text) = (e.edit.parts.iter().position(|p| p.b > t + 0.01), None);
        e.commit();
    }

    fn trim_here(&mut self, e: &mut Editor, before: bool) {
        if e.edit.trim(e.player.time(), before) {
            e.part = None;
            e.commit();
        } else {
            e.edit = e.saved.clone();
            self.toast("كذا ما يبقى شي من الفيديو. حرّك المؤشر أول.");
        }
    }

    fn remove(&mut self, e: &mut Editor) {
        if let Some(i) = e.text.take() {
            self.forget_typing();
            e.edit.texts.remove(i);
        } else if let Some(i) = e.layer.take() {
            self.forget_typing();
            e.edit.layers.remove(i);
        } else if let Some(p) = e.part.and_then(|p| e.edit.parts.get_mut(p)) {
            p.off = !p.off;
        } else {
            return self.toast("اختر مقطع من الشريط أول.");
        }
        e.commit();
    }

    fn add_text(&mut self, e: &mut Editor) {
        let a = e.player.time().clamp(0.0, (e.info.seconds - 0.5).max(0.0));
        e.player.pause();
        e.edit.texts.push(Text::new(a, (a + 4.0).min(e.info.seconds)));
        (e.part, e.text, e.layer) = (None, Some(e.edit.texts.len() - 1), None);
        self.type_now = true;
        e.commit();
    }

    /// Upright, or the whole picture again.
    fn turn(&mut self, e: &mut Editor) {
        e.edit.tall = if e.edit.tall.is_some() { None } else { Some(0.5) };
        e.commit();
    }

    /// Takes the last change back, or brings it back again.
    fn step(&mut self, e: &mut Editor, back: bool) {
        let from = if back { &mut e.undo } else { &mut e.redo };
        if let Some(other) = from.pop() {
            let now = e.saved.clone();
            if back { &mut e.redo } else { &mut e.undo }.push(now);
            e.restore(other);
        }
    }

    /// `small` makes a file that Discord takes, and puts it on the clipboard.
    fn start_export(&mut self, e: &mut Editor, small: bool) {
        let (parts, edit) = (e.edit.kept(), &e.edit);
        if parts.is_empty() {
            return self.toast("كل المقاطع محذوفة. رجّع مقطع واحد على الأقل.");
        }
        if edit.tracks.iter().zip(&e.clean).any(|(t, c)| t.clean && *c != Clean::Ready) {
            return self.toast("انتظر تنقية الصوت تخلص، وبعدها صدّر.");
        }
        if small && parts.iter().map(|p| p.1 - p.0).sum::<f64>() > export::CHAT_SECONDS {
            return self.toast("طويل على ديسكورد. قصّه وخله 5 دقايق أو أقل.");
        }
        let crop = edit.tall.map(|at| {
            // Whole and even numbers, as video wants them.
            let r = upright(Rect::new(0.0, 0.0, e.info.width as f32, e.info.height as f32), at);
            [r.w, r.h, r.x, r.y].map(|v| v as u32 / 2 * 2)
        });
        let texts: Vec<_> = edit.texts.iter().filter(|t| !t.text.trim().is_empty()).cloned().collect();
        let layers: Vec<Layer> = edit.layers.iter().filter(|l| l.on).cloned().collect();
        e.player.pause();
        e.export = Export::Running(0.0);
        export::export(Job {
            file: e.file.clone(),
            dir: e.dir.clone(),
            fps: e.info.fps,
            size: if crop.is_some() { (1080, 1920) } else { (e.info.width, e.info.height) },
            crop,
            small,
            untouched: crop.is_none() && texts.is_empty() && layers.is_empty() && edit.parts.iter().all(|p| !p.off),
            parts,
            texts,
            layers,
            tape: e.tape.clone(),
            first: e.first,
            tracks: edit.tracks.iter().map(|t| (if t.mute { 0.0 } else { t.volume }, t.clean)).collect(),
        });
    }

    fn editor_keys(&mut self, e: &mut Editor) {
        let Some(key) = self.input.key.map(VIRTUAL_KEY) else { return };
        // Whoever walks through the buttons with Tab needs these keys for the buttons.
        let walking = !self.still;
        let step = if self.input.shift { 1.0 / e.info.fps as f64 } else { 1.0 };
        let near = e.player.time();
        let end = e.edit.kept().last().map_or(e.info.seconds, |p| p.1);
        // Mostly those of Premiere Pro, so they need not be learned again.
        match (key, self.input.ctrl, self.input.shift) {
            (VK_Z, true, back) => self.step(e, !back),
            (VK_Y, true, _) => self.step(e, false),
            (VK_M, true, _) => self.start_export(e, false),
            (VK_D, true, _) => self.start_export(e, true),
            (_, true, _) => return,
            (VK_SPACE, ..) if walking => return,
            (VK_SPACE | VK_K, ..) => self.play(e),
            (VK_C | VK_S, ..) => self.split_here(e),
            (VK_Q | VK_I, ..) => self.trim_here(e, true),
            (VK_W | VK_O, ..) => self.trim_here(e, false),
            (VK_DELETE | VK_BACK, ..) => self.remove(e),
            (VK_T, ..) => self.add_text(e),
            (VK_E, ..) => self.open_panel(e),
            (VK_V, ..) => self.turn(e),
            (VK_M, ..) => {
                // Everything, or everything on again.
                let quiet = e.edit.tracks.iter().all(|t| t.mute);
                e.edit.tracks.iter_mut().for_each(|t| t.mute = !quiet);
                e.commit();
            }
            (VK_J, ..) => e.seek(near - 5.0),
            (VK_L, ..) => e.seek(near + 5.0),
            (VK_LEFT, ..) if !walking => e.seek(near - step),
            (VK_RIGHT, ..) if !walking => e.seek(near + step),
            (VK_HOME, ..) => e.seek(e.edit.kept().first().map_or(0.0, |p| p.0)),
            (VK_END, ..) => e.seek(end - 0.05),
            (VK_OEM_PLUS | VK_ADD, ..) => e.closer = 0.12,
            (VK_OEM_MINUS | VK_SUBTRACT, ..) => e.closer = -0.12,
            (VK_ESCAPE, ..) if e.text.is_some() => e.text = None,
            (VK_ESCAPE, ..) if e.layer.is_some() => e.layer = None,
            (VK_ESCAPE, ..) if e.panel => e.panel = false,
            _ => return,
        }
        self.input.key = None;
    }

    // ---- The page ----

    pub fn editor_page(&mut self, bar: Rect, all: Rect) {
        let Some(mut e) = self.editor.take() else { return self.go(Page::Clips) };
        let mut bar = bar;
        self.caption(&mut bar);
        self.blocked = !matches!(e.export, Export::No);
        if !self.blocked {
            self.editor_keys(&mut e);
        }
        if e.text.is_some_and(|i| i >= e.edit.texts.len()) {
            e.text = None;
        }
        if e.layer.is_some_and(|i| i >= e.edit.layers.len()) {
            e.layer = None;
        }
        let mut page = all;
        // As much room for the sounds as they need, but the picture keeps most of the window.
        let count = e.edit.tracks.len();
        let texts = if e.edit.texts.is_empty() { 0.0 } else { 36.0 };
        let fixed = 30.0 + 68.0 + texts + 16.0;
        let lane = ((all.h * 0.5 - fixed) / count.max(1) as f32).clamp(32.0, 48.0);
        let strip = page.bottom(fixed + count as f32 * lane);
        let tools = page.bottom(78.0);
        let mut room = page.pad(20.0, 0.0);
        let side = (e.text.is_some() || e.layer.is_some() || e.panel).then(|| room.right(320.0));
        let room = room.pad(0.0, 6.0);
        self.plain(|u| u.stage(&mut e, room));
        match side {
            Some(side) if e.text.is_some() => self.text_side(&mut e, side),
            Some(side) => self.layers_side(&mut e, side),
            None => {}
        }
        self.tools(&mut e, tools);
        self.strip(&mut e, strip, lane);
        let leave = self.editor_bar(&mut e, bar);
        self.blocked = false;
        let made = self.export_box(&mut e, self.s.size());

        if e.player.playing() {
            // Between video frames the clock and the strip still move.
            unsafe { SetTimer(Some(self.hwnd), 3, 33, None) };
        } else if e.edit.layers.iter().any(|l| l.on) {
            // A figure or a moving picture may still be opening its file.
            unsafe { SetTimer(Some(self.hwnd), 3, 500, None) };
        }
        if leave {
            e.commit();
            drop(e);
            export::tidy();
            return self.go(Page::Clips);
        }
        self.editor = Some(e);
        if let Some(name) = made {
            self.watch(&name);
        }
    }

    /// The strip at the top. True if the user wants to go back.
    fn editor_bar(&mut self, e: &mut Editor, mut bar: Rect) -> bool {
        let th = self.th;
        bar.right(14.0);
        let mut bar = bar.middle(bar.w, 38.0);
        let label = "المقاطع";
        let leave = self.button(id("back", 0), bar.right(self.fit(true, label)), Some(BACK), label, Look::Plain);
        bar.right(16.0);
        bar.left(16.0);
        // A small window has no room for the names of these keys.
        let tight = self.s.size().w < 1200.0;
        let key = |k: &'static str| if tight { "" } else { k };
        let (chat, redo, undo) = (key("Ctrl+D"), key("Ctrl+Y"), key("Ctrl+Z"));
        let wide = |u: &Ui, name: &str, key: &str| u.fit(true, name) + if key.is_empty() { 0.0 } else { u.g().width(key, KEYS) + 16.0 };
        let label = "صدّر الفيديو";
        if self.button_with_key(id("export", 0), bar.left(wide(self, label, key("Ctrl+M"))), SHARE, label, key("Ctrl+M"), Look::Accent) {
            self.start_export(e, false);
        }
        bar.left(8.0);
        let label = "للديسكورد";
        if self.tool(id("chat", 0), bar.left(wide(self, label, chat)), CHAT, label, chat, true) {
            self.start_export(e, true);
        }
        bar.left(8.0);
        let label = "بالطول";
        let look = if e.edit.tall.is_some() { Look::Accent } else { Look::Plain };
        if self.button_with_key(id("tall", 0), bar.left(wide(self, label, key("V"))), PHONE, label, key("V"), look) {
            self.turn(e);
        }
        bar.left(8.0);
        if self.tool(id("redo", 0), bar.left(wide(self, "أعد", redo)), REDO, "أعد", redo, !e.redo.is_empty()) {
            self.step(e, false);
        }
        bar.left(4.0);
        if self.tool(id("undo", 0), bar.left(wide(self, "تراجع", undo)), UNDO, "تراجع", undo, !e.undo.is_empty()) {
            self.step(e, true);
        }
        bar.left(10.0);
        let label = "رجّع الأصل";
        if e.saved != e.fresh && bar.w > self.fit(false, label) {
            if self.button(id("reset", 0), bar.left(self.fit(false, label)), None, label, Look::Quiet) {
                (e.part, e.text, e.layer) = (None, None, None);
                e.edit = e.fresh.clone();
                e.commit();
            }
            bar.left(10.0);
        }
        if bar.w > 60.0 {
            self.label(bar, e.name.trim_end_matches(".mp4"), SMALL, th.muted);
        }
        leave
    }

    /// A button that can be out of use, with its key: under the name if there is room, else beside it.
    pub fn tool(&mut self, id: u64, r: Rect, icon: char, name: &str, key: &str, useful: bool) -> bool {
        let was = self.blocked;
        self.blocked |= !useful;
        let th = self.th;
        if !useful {
            (self.th.text, self.th.raised) = (fade(th.text, 0.35), fade(th.raised, 0.5));
        }
        let hit = self.button_with_key(id, r, icon, name, key, Look::Plain);
        (self.blocked, self.th) = (was, th);
        hit
    }

    fn button_with_key(&mut self, id: u64, mut r: Rect, icon: char, name: &str, key: &str, look: Look) -> bool {
        if key.is_empty() {
            return self.button(id, r, Some(icon), name, look);
        }
        let hit = self.button(id, r, None, "", look);
        let ink = if look == Look::Accent { self.th.ink } else { self.th.text };
        let soft = fade(ink, ink.a * 0.62);
        if r.h < 46.0 {
            r = r.pad(8.0, 0.0);
            let w = self.g().width(key, KEYS);
            self.g().text(r.left(w), key, KEYS, Side::Center, soft);
            self.face(r, Some(icon), name, ink);
        } else {
            r = r.pad(0.0, 5.0);
            self.g().text(r.bottom(17.0), key, KEYS, Side::Center, soft);
            self.face(r, Some(icon), name, ink);
        }
        hit
    }

    /// The picture with its texts, which can be dragged.
    fn stage(&mut self, e: &mut Editor, room: Rect) {
        let ratio = e.info.width as f32 / e.info.height.max(1) as f32;
        let w = room.w.min(room.h * ratio);
        let view = room.middle(w, w / ratio);
        let t = e.player.time();
        // The picture lights up its surroundings, like the screens on the first page.
        let at = ((t / e.film.step) as usize).min(e.film.frames.len().max(1) - 1);
        if e.film.lit != Some(at)
            && let Some(f) = e.film.frames.get(at)
        {
            let (w, h, pixels) = pictures::glow(&f.1);
            if let Ok(b) = self.g().bitmap(w, h, &pixels) {
                e.film.before = e.film.light.replace(b).or(e.film.before.take());
                e.film.lit = Some(at);
                self.set_value(id("light", 0), 0.0);
            }
        }
        let new = self.ease_slow(id("light", 0), 1.0);
        for (b, part) in [(&e.film.before, 1.0 - new), (&e.film.light, new)] {
            if let Some(b) = b {
                self.g().stretch(halo(view), b, self.th.glow * part);
            }
        }
        self.g().fill(view, 14.0, rgb(0));
        if let Some(b) = e.player.frame().and_then(|t| self.s.video(&t).ok()) {
            self.g().image(view, 14.0, &b);
        }
        let h = self.hit(id("picture", 0), view);
        if h.clicked {
            self.beside(e);
            e.commit();
        }
        self.cursor = if h.hover { IDC_ARROW } else { self.cursor };
        self.g().clip(view);
        let whole = view;
        let view = e.edit.tall.map_or(whole, |at| upright(whole, at));
        if e.edit.tall.is_some() {
            let dark = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.72 };
            self.g().fill(Rect { w: view.x - whole.x, ..whole }, 0.0, dark);
            self.g().fill(Rect { x: view.end(), w: whole.end() - view.end(), ..whole }, 0.0, dark);
            self.g().frame(view, 4.0, 2.0, self.th.accent);
            let h = self.hit(id("upright", 0), view);
            if h.hover {
                self.cursor = IDC_SIZEWE;
            }
            let moved = self.input.x - e.grab.x;
            if h.held && self.input.pressed {
                e.grab = Grab { x: self.input.x, a: e.edit.tall.unwrap_or(0.5) as f64, ..Grab::default() };
            } else if h.held && (moved.abs() > 4.0 || e.edit.tall != Some(e.grab.a as f32)) {
                e.edit.tall = Some((e.grab.a as f32 + moved / (whole.w - view.w).max(1.0)).clamp(0.0, 1.0));
            }
            // Not moved: a click, as anywhere else on the picture.
            if h.clicked && e.edit.tall == Some(e.grab.a as f32) {
                self.beside(e);
            }
            if h.held && self.input.released {
                e.commit();
            }
        }
        self.stage_layers(e, view, t);
        for i in 0..e.edit.texts.len() {
            if t < e.edit.texts[i].a || t >= e.edit.texts[i].b {
                continue;
            }
            let area = e.edit.texts[i].draw(self.g(), view);
            let h = self.hit(id("words", i), area);
            if h.hover {
                self.cursor = IDC_SIZEALL;
            }
            if h.held && self.input.pressed {
                e.player.pause();
                (e.text, e.part, e.layer) = (Some(i), None, None);
                self.type_now = self.input.double;
                e.grab = Grab { x: self.input.x, y: self.input.y, a: e.edit.texts[i].x as f64, b: e.edit.texts[i].y as f64 };
            } else if h.held {
                let text = &mut e.edit.texts[i];
                text.x = (e.grab.a as f32 + (self.input.x - e.grab.x) / view.w).clamp(0.0, 1.0);
                text.y = (e.grab.b as f32 + (self.input.y - e.grab.y) / view.h).clamp(0.0, 1.0);
            }
            if h.held && self.input.released {
                e.commit();
            }
            if e.text == Some(i) && !e.player.playing() {
                self.g().frame(area, 6.0, 2.0, self.th.accent);
            }
        }
        self.g().unclip();
    }

    /// A click on the picture beside everything on it. While things are being arranged a missed one must
    /// not start the clip.
    fn beside(&mut self, e: &mut Editor) {
        if e.text.take().is_none() && e.layer.take().is_none() && !e.panel {
            self.play(e);
        }
    }

    fn stage_layers(&mut self, e: &mut Editor, view: Rect, t: f64) {
        let shown: Vec<usize> = (0..e.edit.layers.len()).filter(|i| e.edit.layers[*i].on).collect();
        let Some(painter) = e.painter.as_mut().filter(|_| !shown.is_empty()) else { return };
        painter.tape = Some((e.tape.clone(), t));
        // What shows nothing at this moment, like a song that is paused, could not be found otherwise.
        painter.arranging = (e.panel || e.layer.is_some()) && !e.player.playing();
        self.g().clip(view);
        let boxes = painter.draw(view, &shown.iter().map(|i| &e.edit.layers[*i]).collect::<Vec<_>>());
        self.g().unclip();
        let boxes: Vec<(usize, Rect)> = shown.into_iter().zip(boxes).collect();
        let playing = e.player.playing();
        let mut chosen = if playing { None } else { e.layer };
        let done = self.arrange(view, &mut e.edit.layers, &boxes, &mut chosen);
        if chosen.is_some() {
            if playing {
                e.player.pause();
            }
            if chosen != e.layer {
                (e.layer, e.text, e.part) = (chosen, None, None);
            }
        }
        if done {
            e.commit();
        }
    }

    fn open_panel(&mut self, e: &mut Editor) {
        e.panel = !(e.panel || e.layer.is_some()) || e.text.is_some();
        (e.text, e.layer) = (None, None);
        self.again = true;
    }

    /// The user has picked a file for the chosen layer of the editor, or for a new one.
    pub fn picture_in_editor(&mut self, kind: Sort, file: String) {
        let Some(mut e) = self.editor.take() else { return };
        if e.layer.is_none_or(|i| e.edit.layers.get(i).is_none_or(|l| l.kind != kind)) {
            e.edit.layers.push(Layer { x: 0.5, y: 0.5, size: 0.3, ..Layer::new(1, kind, "") });
            e.layer = Some(e.edit.layers.len() - 1);
        }
        if let Some(l) = e.layer.and_then(|i| e.edit.layers.get_mut(i)) {
            l.take(file);
        }
        e.commit();
        self.editor = Some(e);
    }

    /// The layers of this clip, or the settings of the one that is chosen.
    fn layers_side(&mut self, e: &mut Editor, mut side: Rect) {
        let th = self.th;
        side.left(20.0);
        let view = side.pad(0.0, 6.0);
        let key = id("layers-side", 0);
        let mut c = self.begin_scroll(key, view);
        let mut head = c.top(40.0);
        if let Some(i) = e.layer {
            let old = e.edit.layers[i].clone();
            if self.button(id("layers-back", 0), head.left(34.0).middle(34.0, 34.0), Some(CROSS), "", Look::Quiet) {
                e.layer = None;
            }
            if self.button(id("layers-drop", 0), head.left(34.0).middle(34.0, 34.0), Some(TRASH), "", Look::Quiet) {
                e.layer = Some(i);
                self.remove(e);
            }
            let (icon, name) = face(old.kind);
            self.g().icon(head.right(24.0), icon, 17.0, th.text);
            head.right(8.0);
            self.plain(|u| u.label(head, &title(&old, name), HEAD, th.text));
            if e.layer == Some(i)
                && let Some((l, done)) = self.layer_card(&mut c, i, &old, Some(view.y))
            {
                e.edit.layers[i] = l;
                self.again = true;
                if done {
                    e.commit();
                }
            }
            return self.end_scroll(key, view, c.y);
        }
        if self.button(id("layers-back", 0), head.left(34.0).middle(34.0, 34.0), Some(CROSS), "", Look::Quiet) {
            e.panel = false;
        }
        self.label(head, "أشياء الاستديو", HEAD, th.text);
        if e.tape.layers.is_empty() {
            let apart = self.state.cfg.layers_apart;
            let note = if apart {
                "هذا المقطع انحفظ وما كان معه أشياء. المقاطع الجاية تقدر تعدلها هنا."
            } else {
                "الأشياء بهذا المقطع صارت جزء من الفيديو، وما تتحرك."
            };
            self.g().text(c.top(50.0), note, font(13.0).wrap(), Side::Right, th.muted);
            if !apart {
                if self.button(id("apart-now", 0), c.top(42.0), None, "خلها منفصلة من الحين", Look::Accent) {
                    self.set("layers_apart", "yes");
                    self.toast("المقاطع الجاية تقدر تحرك أشياءها من هنا. آخر الدقايق يبدأ من جديد.");
                }
                c.top(12.0);
            }
        } else {
            self.g().text(c.top(50.0), "اللي تغيره هنا لهذا المقطع بس، والاستديو يبقى مثل ما هو.", font(13.0).wrap(), Side::Right, th.muted);
        }
        let mut change = None;
        for i in (0..e.edit.layers.len()).rev() {
            let l = e.edit.layers[i].clone();
            let row = c.top(42.0).pad(0.0, 2.0);
            let h = self.hit(id("clip-layer", i), row);
            self.g().fill(row, 10.0, if h.hover { th.line } else { th.panel });
            let mut line = row.pad(10.0, 0.0);
            let (icon, name) = face(l.kind);
            let ink = if l.on { th.text } else { th.muted };
            self.g().icon(line.right(20.0), icon, 16.0, ink);
            line.right(10.0);
            if self.toggle(id("clip-layer-on", i), line.left(46.0), l.on) {
                change = Some(i);
            }
            line.left(6.0);
            self.plain(|u| u.label(line, &title(&l, name), font(14.0).bold(), ink));
            if h.clicked && change.is_none() {
                (e.layer, e.part) = (Some(i), None);
            }
        }
        if let Some(i) = change {
            e.edit.layers[i].on ^= true;
            e.commit();
        }
        c.top(8.0);
        let mut row = c.top(42.0);
        let half = (row.w - 8.0) / 2.0;
        let room = e.edit.layers.len() < MOST_LAYERS;
        for (k, kind) in [Sort::Image, Sort::Shape].into_iter().enumerate() {
            let (icon, name) = face(kind);
            let b = row.right(half);
            row.right(8.0);
            if !self.tool(id("clip-add", k), b, icon, name, "", room) {
                continue;
            }
            if kind == Sort::Image {
                self.send("picture");
            } else {
                e.edit.layers.push(Layer::new(1, kind, ""));
                (e.layer, e.part) = (Some(e.edit.layers.len() - 1), None);
                e.commit();
            }
        }
        self.end_scroll(key, view, c.y + 6.0);
    }

    fn text_side(&mut self, e: &mut Editor, mut side: Rect) {
        let (th, Some(i)) = (self.th, e.text) else { return };
        side.left(20.0);
        let card = Rect { h: (side.h - 12.0).min(324.0), y: side.y + 6.0, ..side };
        self.card(card);
        let mut c = card.pad(18.0, 14.0);
        let mut head = c.top(34.0);
        self.label(head.right(120.0), "النص", HEAD, th.text);
        if self.button(id("drop-text", 0), head.left(34.0), Some(TRASH), "", Look::Quiet) {
            return self.remove(e);
        }
        c.top(8.0);
        let words = c.top(72.0);
        self.g().fill(words, 12.0, th.field);
        self.g().frame(words, 12.0, 1.0, th.line);
        // Windows would show its box above the one about exporting.
        if !self.blocked {
            let (text, done) = self.typing(id("text", i), words.pad(11.0, 8.0), &e.edit.texts[i].text.clone(), 15.0, true);
            if let Some(t) = text {
                e.edit.texts[i].text = t;
                self.again = true;
            }
            if done {
                e.commit();
            }
        }
        c.top(12.0);
        let mut row = c.top(32.0);
        self.label(row.right(52.0), "الحجم", BODY, th.text);
        if let Some((v, done)) = self.slider(id("text-size", 0), row.pad(8.0, 0.0), (e.edit.texts[i].size - 0.03) / 0.22) {
            e.edit.texts[i].size = 0.03 + v * 0.22;
            if done {
                e.commit();
            }
        }
        c.top(8.0);
        let mut row = c.top(36.0);
        let step = row.w / INKS.len() as f32;
        for (k, ink) in INKS.iter().enumerate() {
            let r = row.right(step);
            let h = self.hit(id("ink", k), r);
            let m = r.middle(26.0, 26.0);
            self.g().circle(m.x + 13.0, m.y + 13.0, if h.hover { 13.5 } else { 12.5 }, rgb(*ink));
            self.g().frame(m, 13.0, 1.0, th.line);
            if e.edit.texts[i].ink == k {
                self.g().frame(r.middle(34.0, 34.0), 17.0, 2.5, th.text);
            }
            if h.clicked {
                e.edit.texts[i].ink = k;
                e.commit();
            }
        }
        c.top(8.0);
        let mut row = c.top(34.0);
        self.label(row.right(120.0), "خلفية", BODY, th.text);
        if self.toggle(id("text-back", 0), row.left(46.0), e.edit.texts[i].back) {
            e.edit.texts[i].back ^= true;
            e.commit();
        }
        c.top(4.0);
        if card.foot() - c.y > 54.0 {
            self.label(c.top(44.0), "اسحبه فوق الفيديو لتغيير مكانه، ومدّه في الشريط لتغيير وقته.", font(12.5).wrap(), th.muted);
        }
    }

    fn tools(&mut self, e: &mut Editor, r: Rect) {
        let th = self.th;
        let mut row = r.pad(20.0, 11.0);
        let part = e.part.and_then(|p| e.edit.parts.get(p)).copied();
        let remove = if part.is_some_and(|p| p.off) { "رجّعه" } else { "احذف" };
        let actions = [
            (CUT, "قص", "C"),
            (FROM, "ابدأ هنا", "Q"),
            (UNTIL, "وقّف هنا", "W"),
            (TRASH, remove, "Delete"),
            (LETTERS, "أضف نص", "T"),
            (LAYERS, "الأشياء", "E"),
        ];
        for (k, (icon, name, key)) in actions.into_iter().enumerate() {
            let b = row.right(self.fit(true, name) - 16.0);
            row.right(6.0);
            if self.tool(id("tool", k), b, icon, name, key, k != 3 || part.is_some() || e.text.is_some() || e.layer.is_some()) {
                match k {
                    0 => self.split_here(e),
                    1 | 2 => self.trim_here(e, k == 1),
                    3 => self.remove(e),
                    4 => self.add_text(e),
                    _ => self.open_panel(e),
                }
            }
        }
        // Under the middle of the picture if there is room for it, else at the other end.
        let wide = row.w > r.w / 2.0 + 112.0;
        let play = if wide { Rect { x: r.x + r.w / 2.0 - 104.0, w: 208.0, ..row } } else { row.left(208.0) };
        let near = e.player.time();
        self.plain(|u| {
            let mut play = play;
            for (k, icon, by, key) in [(0, BACKWARD, -5.0, "J"), (1, FORWARD, 5.0, "L")] {
                let b = if k == 0 { play.left(74.0) } else { play.right(74.0) };
                let name = if k == 0 { "-5s" } else { "+5s" };
                if u.button_with_key(id("skip", k), b, icon, name, key, Look::Quiet) {
                    e.seek(near + by);
                }
            }
            let b = Rect { h: 42.0, ..play }.middle(42.0, 42.0);
            let h = u.hit(id("play", 0), b);
            let t = u.ease(id("play", 0), h.hover as u8 as f32);
            u.g().circle(b.x + 21.0, b.y + 20.0, 20.0 + t, blend(th.accent, th.white, t * 0.2));
            u.g().icon(Rect { y: b.y - 1.0, ..b }, if e.player.playing() { PAUSE } else { PLAY }, 17.0, th.ink);
            u.g().text(play.bottom(16.0).pad(-20.0, 0.0), "Space", KEYS, Side::Center, th.muted);
            if h.clicked {
                u.play(e);
            }
        });
        if !wide {
            row.left(10.0);
        }
        let length: f64 = e.edit.kept().iter().map(|p| p.1 - p.0).sum();
        let f = font(17.0).heavy();
        self.g().text(row.left(74.0), &stamp(near), f, Side::Left, th.text);
        self.g().text(row.left(150.0), &say!("طول المقطع {}", "Length {}", stamp(length)), SMALL, Side::Right, th.muted);
    }

    /// Time runs from the left here, as in every video editor.
    fn strip(&mut self, e: &mut Editor, r: Rect, lane_h: f32) {
        let th = self.th;
        self.g().fill(r, 0.0, fade(th.panel, 0.8));
        self.g().line(r.x, r.y, r.end(), r.y, 1.0, th.line);
        let mut area = r;
        area.bottom(10.0);
        area.left(20.0);
        let names = area.right(384.0).pad(16.0, 0.0);
        let time = area;
        let mouse = self.input.x;
        let over = time.has(mouse, self.input.y) && !self.blocked;
        let mut zoom = (e.zoom + std::mem::take(&mut e.closer)).clamp(0.0, 1.0);
        if over && self.input.wheel != 0.0 {
            let turn = std::mem::take(&mut self.input.wheel);
            if self.input.ctrl {
                zoom = (zoom + turn * 0.08).clamp(0.0, 1.0);
            } else {
                e.left -= turn as f64 * visible(e.info.seconds, time.w, zoom) * 0.15;
            }
        }
        self.names(e, names, &mut zoom, lane_h);
        self.plain(|u| u.lanes(e, time, zoom, over.then_some(mouse), lane_h));
    }

    /// The strip itself, without the names of its rows. `mouse` is where it is, if it is here.
    fn lanes(&mut self, e: &mut Editor, time: Rect, zoom: f32, mouse: Option<f32>, lane_h: f32) {
        let th = self.th;
        let all = e.info.seconds;
        let span = |zoom: f32| visible(all, time.w, zoom);
        if zoom != e.zoom {
            // The place that stays put: under the mouse, or the playing position.
            let at = mouse.map_or(e.player.time(), |m| e.left + ((m - time.x) / time.w) as f64 * span(e.zoom));
            e.left = at - (at - e.left) / span(e.zoom) * span(zoom);
            e.zoom = zoom;
            self.again = true;
        }
        let wide = span(e.zoom);
        let now = e.player.time();
        if e.player.playing() && (now < e.left || now > e.left + wide * 0.97) {
            e.left = now - wide * 0.05;
        }
        e.left = e.left.clamp(0.0, all - wide);
        let left = e.left;
        let x = move |t: f64| time.x + ((t - left) / wide) as f32 * time.w;
        let t_at = move |x: f32| left + ((x - time.x) / time.w) as f64 * wide;
        let seconds = move |px: f32| (px / time.w) as f64 * wide;
        let bar = |a: f64, b: f64, row: Rect| Rect { x: x(a) + 1.0, w: (x(b) - x(a) - 2.0).max(1.0), ..row };

        self.g().clip(time.pad(-8.0, 0.0));
        // Anywhere that is not something else moves the playing position.
        let ground = self.hit(id("ground", 0), time);
        self.cursor = if ground.hover { IDC_ARROW } else { self.cursor };
        if ground.held && !self.input.pressed {
            e.seek(t_at(self.input.x));
        }
        let mut rows = time;
        let ruler = rows.top(30.0);
        let steps = [0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0];
        let step = steps.into_iter().find(|s| (s / wide) as f32 * time.w >= 84.0).unwrap_or(7200.0);
        let mut t = (left / step).floor() * step;
        while t < left + wide {
            for k in 1..5 {
                let x = x(t + step * k as f64 / 5.0);
                self.g().line(x, ruler.foot() - 6.0, x, ruler.foot() - 2.0, 1.0, th.line);
            }
            self.g().line(x(t), ruler.y + 16.0, x(t), ruler.foot() - 2.0, 1.0, fade(th.muted, 0.7));
            let text = if step < 1.0 { stamp(t) } else { crate::ui::pages::clock(t.round() as i64) };
            if x(t) + 40.0 < time.end() {
                self.g().text(Rect::new(x(t) + 6.0, ruler.y, 80.0, 27.0), &text, font(12.0), Side::Left, th.muted);
            }
            t += step;
        }

        let mut pressed = None;
        let lane = rows.top(68.0).pad(0.0, 4.0);
        for (i, p) in e.edit.parts.iter().enumerate() {
            let b = bar(p.a, p.b, lane);
            let shown = b.both(time);
            if shown.w <= 0.0 {
                continue;
            }
            let h = self.hit(id("part", i), b);
            if h.held {
                pressed = Some(i);
            }
            self.g().round_clip(shown, 10.0);
            self.g().fill(shown, 0.0, th.raised);
            // Pictures stay with their time while the strip is moved.
            let w = lane.h * 16.0 / 9.0;
            let mut k = (seconds(w).recip() * t_at(shown.x)).floor();
            while x(k * seconds(w)) < shown.end() {
                let at = ((k + 0.5) * seconds(w) / e.film.step).max(0.0) as usize;
                if let Some(f) = e.film.frames.get(at.min(e.film.frames.len().max(1) - 1)) {
                    self.g().stretch(Rect::new(x(k * seconds(w)), lane.y, w + 0.5, lane.h), &f.0, if p.off { 0.18 } else { 1.0 });
                }
                k += 1.0;
            }
            if p.off && shown.w > 60.0 {
                self.g().text(shown, tr("محذوف"), SMALL.bold(), Side::Center, th.muted);
            }
            self.g().unround();
            if e.part == Some(i) {
                self.g().frame(b, 10.0, 3.0, th.accent);
            } else {
                self.g().frame(b, 10.0, 1.0, if h.hover { th.muted } else { th.line });
            }
        }
        if let Some(i) = pressed {
            if self.input.pressed {
                (e.part, e.text, e.layer) = (Some(i), None, None);
            }
            e.seek(t_at(self.input.x));
        }
        for i in 1..e.edit.parts.len() {
            let edge = Rect::new(x(e.edit.parts[i].a) - 6.0, lane.y, 12.0, lane.h);
            let h = self.hit(id("edge", i), edge);
            if h.hover {
                self.cursor = IDC_SIZEWE;
                self.g().fill(edge.middle(4.0, lane.h - 14.0), 2.0, th.white);
            }
            if h.held && self.input.pressed {
                e.grab = Grab { x: self.input.x, a: e.edit.parts[i].a, ..Grab::default() };
            } else if h.held {
                let (low, high) = (e.edit.parts[i - 1].a + 0.1, e.edit.parts[i].b - 0.1);
                let to = (e.grab.a + seconds(self.input.x - e.grab.x)).max(low).min(high);
                (e.edit.parts[i - 1].b, e.edit.parts[i].a) = (to, to);
                e.seek(to);
            }
            if h.held && self.input.released {
                e.commit();
            }
        }
        // Handles at both ends of what is kept.
        let kept = e.edit.kept();
        if let (Some(first), Some(last)) = (kept.first(), kept.last()) {
            for (k, t) in [first.0, last.1].into_iter().enumerate() {
                let r = Rect::new(if k == 0 { x(t) } else { x(t) - 13.0 }, lane.y, 13.0, lane.h);
                let h = self.hit(id("end", k), r.pad(-3.0, 0.0));
                let lit = self.ease(id("end", k), (h.hover || h.held) as u8 as f32);
                self.g().fill(r, 6.0, blend(th.accent, th.white, lit * 0.4));
                self.g().fill(r.middle(2.5, 20.0), 1.2, th.ink);
                if h.hover || h.held {
                    self.cursor = IDC_SIZEWE;
                }
                if h.held && self.input.pressed {
                    (e.part, e.text, e.layer) = (None, None, None);
                    e.player.pause();
                    e.grab = Grab { x: self.input.x, a: t, ..Grab::default() };
                } else if h.held && self.input.x != e.grab.x {
                    e.edit.parts = e.saved.parts.clone();
                    let to = e.edit.end_at(e.grab.a + seconds(self.input.x - e.grab.x), k == 0);
                    e.seek(to);
                }
                if h.held && self.input.released {
                    e.commit();
                }
            }
        }

        if !e.edit.texts.is_empty() {
            let lane = rows.top(36.0).pad(0.0, 3.0);
            for i in 0..e.edit.texts.len() {
                let t = &e.edit.texts[i];
                let b = bar(t.a, t.b, lane);
                let chosen = e.text == Some(i);
                self.g().fill(b, 9.0, if chosen { th.accent } else { th.line });
                let ink = if chosen { th.ink } else { th.text };
                self.g().text(b.both(time).pad(12.0, 0.0), &t.text.replace('\n', " "), SMALL.bold(), Side::Center, ink);
                let ends = [b, Rect { w: 9.0, ..b }, Rect { x: b.end() - 9.0, w: 9.0, ..b }];
                for (k, r) in ends.into_iter().enumerate() {
                    let h = self.hit(id("bar", i * 4 + k), r);
                    if h.hover {
                        self.cursor = if k == 0 { IDC_SIZEALL } else { IDC_SIZEWE };
                    }
                    if h.held && self.input.pressed {
                        (e.text, e.part, e.layer) = (Some(i), None, None);
                        e.grab = Grab { x: self.input.x, a: e.edit.texts[i].a, b: e.edit.texts[i].b, ..Grab::default() };
                    } else if h.held {
                        let (g, d, t) = (e.grab, seconds(self.input.x - e.grab.x), &mut e.edit.texts[i]);
                        match k {
                            0 => {
                                t.a = (g.a + d).min(all - (g.b - g.a)).max(0.0);
                                t.b = t.a + g.b - g.a;
                            }
                            1 => t.a = (g.a + d).max(0.0).min(g.b - 0.2),
                            _ => t.b = (g.b + d).min(all).max(g.a + 0.2),
                        }
                    }
                    if h.held && self.input.released {
                        e.commit();
                    }
                }
            }
        }

        let sounds = rows;
        for i in 0..e.edit.tracks.len() {
            let lane = rows.top(lane_h).pad(0.0, 3.0);
            let color = th.track(i, e.voice(i));
            let on = e.heard(i) > 0.0;
            self.g().fill(lane, 9.0, fade(color, if on { 0.13 } else { 0.05 }));
            let ink = if on { color } else { th.line };
            // Louder settings show as taller waves.
            let tall = e.edit.tracks[i].volume.sqrt();
            let mut at = time.x + 2.0;
            while at < time.end() - 2.0 {
                let from = (t_at(at) * PEAKS) as usize;
                let to = ((t_at(at + 3.0) * PEAKS) as usize).max(from + 1).min(e.peaks[i].len());
                let loud = e.peaks[i].get(from..to).and_then(|p| p.iter().max()).copied().unwrap_or(0) as f32 / 255.0;
                let h = ((loud * tall).min(1.0) * (lane.h - 8.0)).max(1.5);
                self.g().line(at + 1.0, lane.y + (lane.h - h) / 2.0, at + 1.0, lane.y + (lane.h + h) / 2.0, 2.0, ink);
                at += 3.0;
            }
        }
        for p in e.edit.parts.iter().filter(|p| p.off) {
            self.g().fill(bar(p.a, p.b, sounds).both(time), 0.0, fade(th.bg, 0.78));
        }
        let head = x(now);
        self.g().line(head, time.y + 10.0, head, time.foot(), 2.0, th.text);
        self.g().fill(Rect::new(head - 6.0, time.y + 4.0, 12.0, 15.0), 4.0, th.text);
        self.g().unclip();
    }

    /// What each row of the strip is, with the controls of the sounds.
    fn names(&mut self, e: &mut Editor, r: Rect, zoom: &mut f32, lane_h: f32) {
        let th = self.th;
        let mut rows = r;
        let mut row = rows.top(30.0);
        self.g().icon(row.right(24.0), ZOOM, 14.0, th.muted);
        if let Some((v, _)) = self.slider(id("zoom", 0), row.right(150.0).pad(10.0, 0.0), *zoom) {
            *zoom = v;
        }
        let row = rows.top(68.0);
        let mut words = row.middle(row.w, 44.0);
        self.label(words.top(24.0), "الفيديو", BODY.bold(), th.text);
        self.label(words, "اسحب الأطراف الملونة للقص", font(12.5), th.muted);
        if !e.edit.texts.is_empty() {
            self.label(rows.top(36.0), "النصوص", BODY.bold(), th.text);
        }
        for i in 0..e.edit.tracks.len() {
            let mut row = rows.top(lane_h).pad(0.0, 1.0);
            let (track, color, voice) = (e.edit.tracks[i], th.track(i, e.voice(i)), e.voice(i));
            let on = e.heard(i) > 0.0;
            if self.button(id("mute", i), row.right(30.0).middle(30.0, 30.0), Some(if track.mute { MUTE } else { LOUD }), "", Look::Quiet) {
                e.edit.tracks[i].mute ^= true;
                e.commit();
            }
            let dot = row.right(18.0);
            self.g().circle(dot.x + 9.0, dot.y + dot.h / 2.0, 4.5, if on { color } else { th.line });
            self.label(row.right(94.0), &e.names[i].clone(), SMALL.bold(), if on { th.text } else { th.muted });
            let alone = e.solo == Some(i);
            let b = row.left(30.0).middle(30.0, 30.0);
            if alone {
                self.g().fill(b, 11.0, color);
            }
            let look = if alone { Look::Accent } else { Look::Quiet };
            if self.button(id("solo", i), b, Some(PHONES), "", look) {
                e.solo = (!alone).then_some(i);
                e.volumes();
                if !alone {
                    self.toast(say!("تسمع {} لحاله. التصدير ما يتغير.", "You hear only {}. The export stays the same.", tr(&e.names[i])));
                }
            }
            // Only voices have a background worth removing.
            if voice || e.edit.tracks.len() == 1 || ["مكالم", "call", "Call"].iter().any(|w| e.names[i].contains(w)) {
                let text = if track.clean && e.clean[i] == Clean::Busy { "لحظة" } else { "نقّي" };
                let look = if track.clean { Look::Accent } else { Look::Plain };
                if self.button(id("clean", i), row.left(56.0).middle(54.0, 28.0), None, text, look) {
                    e.edit.tracks[i].clean ^= true;
                    e.commit();
                }
            } else {
                row.left(56.0);
            }
            let percent = row.left(40.0);
            self.tint = Some(if on { color } else { th.muted });
            let moved = self.volume(id("volume", i), row.pad(9.0, 0.0), track.volume);
            self.tint = None;
            if let Some((v, done)) = moved {
                e.edit.tracks[i].volume = v;
                e.volumes();
                if done {
                    e.commit();
                }
            }
            let text = format!("{}%", (e.edit.tracks[i].volume * 100.0).round());
            self.g().text(percent, &text, font(12.0), Side::Center, th.muted);
        }
    }

    /// Says how the export goes. Returns the finished video if the user wants to see it.
    fn export_box(&mut self, e: &mut Editor, all: Rect) -> Option<String> {
        let th = self.th;
        if let Export::No = e.export {
            return None;
        }
        self.g().fill(all, 0.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.66 });
        let card = all.middle(480.0, 200.0);
        self.g().fill(card, 20.0, th.field);
        let mut c = card.pad(28.0, 26.0);
        match &e.export {
            Export::Done(name, copied) => {
                let (name, copied) = (name.clone(), *copied);
                self.label(c.top(36.0), if copied { "جاهز للديسكورد" } else { "الفيديو جاهز" }, font(22.0).heavy(), th.text);
                let text = if copied { tr("نسخته لك. افتح المحادثة واضغط Ctrl+V.") } else { &name };
                self.label(c.top(30.0), text, SMALL, th.muted);
                let mut row = c.bottom(44.0);
                if self.button(id("done", 0), row.right(130.0), Some(PLAY), "شغّله", Look::Accent) {
                    e.export = Export::No;
                    return Some(name);
                }
                row.right(8.0);
                if self.button(id("done", 1), row.right(140.0), Some(FOLDER), "وين الملف", Look::Plain) {
                    self.send(format!("reveal {name}"));
                }
                let escape = self.input.key == Some(VK_ESCAPE.0);
                if self.button(id("done", 2), row.left(110.0), Some(CROSS), "إغلاق", Look::Quiet) || escape {
                    e.export = Export::No;
                    self.again = true;
                }
            }
            Export::Running(part) => {
                let part = *part;
                let mut head = c.top(36.0);
                self.g().text(head.left(90.0), &format!("{}%", (part * 100.0) as u32), font(22.0).heavy(), Side::Left, th.text);
                self.label(head, "جاري التصدير", font(22.0).heavy(), th.text);
                c.top(16.0);
                let mut bar = c.top(10.0);
                self.g().fill(bar, 5.0, th.raised);
                let shown = self.ease(id("export-bar", 0), part);
                self.g().fill(bar.right(bar.w * shown), 5.0, th.accent);
                let mut row = c.bottom(44.0);
                if self.button(id("cancel", 0), row.left(120.0), None, "إلغاء", Look::Plain) {
                    export::cancel();
                }
            }
            Export::No => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_have_names() {
        let names = |list: &[&str]| track_names(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(names(&["الكل", "لعبة", "المايك"]), ["لعبة", "المايك"]);
        assert_eq!(names(&["SoundHandler"; 4])[2], "المايك");
        assert_eq!((names(&["SoundHandler"; 3]), names(&["x"])), (vec!["الصوت 1".into(), "الصوت 2".into()], vec!["الصوت".to_string()]));
        assert!(names(&[]).is_empty());
    }

    #[test]
    fn upright_parts_stay_inside() {
        let r = upright(Rect::new(0.0, 0.0, 2560.0, 1440.0), 1.0);
        assert_eq!((r.x, r.y, r.w, r.h), (1750.0, 0.0, 810.0, 1440.0));
        // A screen that is upright itself stays as it is.
        let r = upright(Rect::new(0.0, 0.0, 1080.0, 1920.0), 0.3);
        assert_eq!((r.x, r.w, r.h), (0.0, 1080.0, 1920.0));
    }

    #[test]
    fn ends_move_both_ways() {
        let fresh = Edit::fresh(&Info { seconds: 10.0, ..Info::default() }, 1, vec![]);
        let mut e = fresh.clone();
        assert_eq!((e.end_at(3.0, true), e.end_at(8.0, false)), (3.0, 8.0));
        assert_eq!((e.kept(), e.parts.len()), (vec![(3.0, 8.0)], 3));
        e.end_at(1.0, true);
        assert_eq!((e.kept(), e.parts.len()), (vec![(1.0, 8.0)], 3));
        e.end_at(-5.0, true);
        e.end_at(99.0, false);
        assert_eq!(e, fresh);
        // Not past the other end, and cuts in between survive.
        e.split(5.0);
        assert_eq!(e.end_at(20.0, true), 9.8);
        e.end_at(0.0, true);
        assert_eq!(e.kept(), [(0.0, 10.0)]);
    }

    #[test]
    fn cuts_and_keeps() {
        let fresh = Edit::fresh(&Info { seconds: 10.0, ..Info::default() }, 1, vec![]);
        let mut e = fresh.clone();
        assert!(e.split(4.0) && e.split(6.0) && !e.split(4.03));
        assert_eq!(e.kept(), [(0.0, 10.0)]);
        e.parts[1].off = true;
        assert_eq!(e.kept(), [(0.0, 4.0), (6.0, 10.0)]);
        assert!(e.trim(2.0, true) && e.trim(9.0, false));
        assert_eq!(e.kept(), [(2.0, 4.0), (6.0, 9.0)]);
        e.texts.push(Text::new(1.0, 3.0));
        e.tall = Some(0.25);
        assert_eq!(Edit::read(&e.write(), &fresh).as_ref(), Some(&e));
        // The layers of an edit are its own; an older one takes those of the clip.
        e.layers = vec![Layer::new(1, Sort::Shape, ""), Layer::new(1, Sort::Text, "a \"b\"")];
        assert_eq!(Edit::read(&e.write(), &fresh).as_ref(), Some(&e));
        let bare = e.write().replace("\"layers\"", "\"x\"");
        let with = Edit { layers: vec![Layer::new(1, Sort::Clock, "")], ..fresh.clone() };
        assert_eq!(Edit::read(&bare, &with).map(|e| e.layers), Some(with.layers));
        // Edits from before there were upright ones.
        let old = e.write().replace("\"tall\":0.25,", "");
        assert_eq!(Edit::read(&old, &fresh).map(|e| e.tall), Some(None));
        // Notes about another recording of the same name do not fit.
        assert!(Edit::read(&e.write(), &Edit::fresh(&Info { seconds: 9.0, ..Info::default() }, 1, vec![])).is_none());
        assert!(Edit::read(&e.write(), &Edit::fresh(&Info { seconds: 10.0, ..Info::default() }, 3, vec![])).is_none());
        assert!(!e.trim(9.5, true));
    }
}
