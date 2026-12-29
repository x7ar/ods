//! What layers react to, kept beside a recording that was made without them: keys, voice, mouse,
//! songs and the camera's pictures. With it the editor draws them again, wherever they are moved.
use crate::record::audio::{self, now};
use crate::record::store::{Data, cache};
use crate::studio::music::{self, Song};
use crate::studio::{self, Kind, Layer, camera, pad, paint};
use crate::ui::pictures::{Pixels, decode, jpeg};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Imaging::GUID_WICPixelFormat32bppBGR;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::SystemTimeToFileTime;
use windows::Win32::UI::WindowsAndMessaging::*;

const SECOND: i64 = 10_000_000;
/// Stands for any key, for figures that only move their hands. Which key it was is not kept.
pub const ANY: u16 = 0xff;
/// How long pictures of a camera wait in memory before they go to the disk together.
const CHUNK: i64 = 5 * SECOND;
/// The longer side of the camera's pictures here.
// shortcut: about 1 MB for each second of a camera; let the graphics card encode them if that is too much.
const SHOT: u32 = 720;
const SIGN: &[u8; 8] = b"RECTAPE1";

/// Local time in 100 ns since 1601.
pub fn wall() -> i64 {
    let mut f = Default::default();
    let _ = unsafe { SystemTimeToFileTime(&GetLocalTime(), &mut f) };
    (f.dwHighDateTime as i64) << 32 | f.dwLowDateTime as i64
}

/// Where the mouse is on the main screen: from -1 to 1, to the right and up.
pub fn mouse() -> [f32; 2] {
    let mut p = POINT::default();
    let (w, h) = unsafe {
        let _ = GetCursorPos(&mut p);
        (GetSystemMetrics(SM_CXSCREEN).max(1) as f32, GetSystemMetrics(SM_CYSCREEN).max(1) as f32)
    };
    [(p.x as f32 / w * 2.0 - 1.0).clamp(-1.0, 1.0), (1.0 - p.y as f32 / h * 2.0).clamp(-1.0, 1.0)]
}

// ---- While something is captured ----

/// Pictures of a camera, one after the other as JPEG: when each was taken, where it begins and its length.
type Shots = Vec<(i64, usize, usize)>;

#[derive(Default)]
struct Reel {
    done: VecDeque<(Arc<Data>, Shots)>,
    bytes: Vec<u8>,
    shots: Shots,
    seen: u64,
}

#[derive(Default)]
struct Kept {
    keys: VecDeque<(i64, u16, bool)>,
    /// Voice and mouse.
    points: VecDeque<(i64, [f32; 3])>,
    /// Sticks and triggers of the controller.
    sticks: VecDeque<(i64, [f32; 6])>,
    songs: VecDeque<(i64, Option<Song>)>,
    cameras: HashMap<String, Reel>,
}

#[derive(Default)]
pub struct Live(Mutex<Kept>);

static LIVE: Mutex<Weak<Live>> = Mutex::new(Weak::new());
/// Nothing before this time is needed for a recording that runs, and this much always is.
static SINCE: AtomicI64 = AtomicI64::new(i64::MAX);
static KEEP: AtomicI64 = AtomicI64::new(0);

/// `since` is when the oldest recording that still runs began. To be called every few seconds.
pub fn keep(since: Option<i64>, seconds: u32) {
    /// When something from before `since` was last needed.
    static SEEN: AtomicI64 = AtomicI64::new(0);
    let new = since.unwrap_or(i64::MAX);
    if new <= SINCE.load(Relaxed) {
        SEEN.store(now(), Relaxed);
        SINCE.store(new, Relaxed);
    } else if now() - SEEN.load(Relaxed) > 60 * SECOND {
        // A recording that has just ended still needs what it was made with.
        SINCE.store(new, Relaxed);
    }
    KEEP.store(seconds as i64 * SECOND, Relaxed);
}

/// Starts to collect, or joins in. It ends with the last one that holds the result.
pub fn open(folder: &Path, memory: bool) -> Arc<Live> {
    let mut only = LIVE.lock().unwrap();
    if let Some(l) = only.upgrade() {
        return l;
    }
    let live = Arc::new(Live::default());
    *only = Arc::downgrade(&live);
    let (weak, folder) = (only.clone(), folder.to_path_buf());
    std::thread::spawn(move || collect(weak, &folder, memory));
    live
}

/// The layers whose life is kept.
fn apart() -> Vec<Layer> {
    let set = studio::now();
    if set.apart { set.layers.iter().filter(|l| l.on && l.apart()).cloned().collect() } else { vec![] }
}

fn collect(live: Weak<Live>, folder: &Path, memory: bool) {
    let _ = wasapi::initialize_mta().ok();
    let mut changes = u32::MAX;
    let (mut codes, mut figure, mut pads): (Vec<u16>, bool, bool) = (vec![], false, false);
    let mut down = [false; 256];
    let (mut song, mut cameras) = (None, HashMap::new());
    let mut turn = 0u32;
    while let Some(l) = live.upgrade() {
        if studio::changes() != changes {
            changes = studio::changes();
            let layers = apart();
            codes = layers.iter().flat_map(paint::codes).collect();
            pads = layers.iter().any(|l| l.kind == Kind::Pad);
            codes.sort();
            codes.dedup();
            figure = layers.iter().any(|l| l.kind == Kind::Figure);
            if figure {
                codes.extend(paint::CLICKS.iter().filter(|c| !codes.contains(c)).copied().collect::<Vec<_>>());
            }
            song = layers.iter().any(|l| l.kind == Kind::Music).then(music::open);
            cameras.retain(|name, _| layers.iter().any(|l| l.kind == Kind::Camera && l.text == *name));
            for l in layers.iter().filter(|l| l.kind == Kind::Camera) {
                cameras.entry(l.text.clone()).or_insert_with(|| camera::open(&l.text));
            }
        }
        turn += 1;
        let time = now();
        // The camera's pictures are made small before anybody has to wait for them.
        let mut shots = vec![];
        for (name, feed) in &cameras {
            let seen = l.0.lock().unwrap().cameras.get(name).map_or(0, |r| r.seen);
            let p = feed.picture.lock().unwrap();
            if p.count != seen && p.count > 0 {
                let picture = (p.w, p.h, p.pixels.clone());
                let count = p.count;
                drop(p);
                if let Ok(j) = jpeg(&picture, SHOT) {
                    shots.push((name.clone(), count, j));
                }
            }
        }
        {
            let mut k = l.0.lock().unwrap();
            let typing = figure.then(|| (ANY, paint::typing()));
            for (code, is) in codes.iter().map(|c| (*c, paint::pressed(*c))).chain(typing) {
                if std::mem::replace(&mut down[code as usize], is) != is {
                    k.keys.push_back((time, code, is));
                }
            }
            if figure && turn.is_multiple_of(2) {
                let [x, y] = mouse();
                let new = [audio::voice().unwrap_or(0.0), x, y];
                if k.points.back().is_none_or(|p| p.1 != new) {
                    k.points.push_back((time, new));
                }
            }
            if pads {
                let new = pad::now().unwrap_or_default().axes;
                if k.sticks.back().is_none_or(|p| p.1 != new) {
                    k.sticks.push_back((time, new));
                }
            }
            if let Some(feed) = &song {
                let new = feed.song.lock().unwrap().clone();
                if !k.songs.back().is_some_and(|s| same(&s.1, &new)) {
                    k.songs.push_back((time, new.map(|s| s.later(0.0))));
                }
            }
            for (name, count, j) in shots {
                let r = k.cameras.entry(name).or_default();
                r.seen = count;
                r.shots.push((time, r.bytes.len(), j.len()));
                r.bytes.extend(j);
                if time - r.shots[0].0 > CHUNK {
                    let (bytes, shots) = (std::mem::take(&mut r.bytes), std::mem::take(&mut r.shots));
                    match store(folder, memory, bytes) {
                        Ok(data) => r.done.push_back((Arc::new(data), shots)),
                        Err(e) => crate::log(&format!("camera pictures: {e}")),
                    }
                }
            }
            if turn.is_multiple_of(64) {
                k.forget(SINCE.load(Relaxed).min(time - KEEP.load(Relaxed)) - 60 * SECOND);
            }
        }
        drop(l);
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn store(folder: &Path, memory: bool, bytes: Vec<u8>) -> std::io::Result<Data> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    if memory {
        return Ok(Data::Memory(bytes));
    }
    let path = cache(folder).join(format!("camera-{}-{}.bin", now(), COUNT.fetch_add(1, Relaxed)));
    std::fs::create_dir_all(cache(folder))?;
    std::fs::write(&path, bytes)?;
    Ok(Data::Disk(path))
}

/// Whether a song simply went on.
fn same(a: &Option<Song>, b: &Option<Song>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            let cover = |s: &Song| s.cover.as_ref().map(Arc::as_ptr);
            (&a.title, &a.artist, a.playing, cover(a)) == (&b.title, &b.artist, b.playing, cover(b)) && (a.at() - b.at()).abs() < 1.5
        }
        _ => false,
    }
}

/// What still counted at `from`, and everything until `to`.
fn part<T: Clone>(list: &VecDeque<(i64, T)>, from: i64, to: i64) -> Vec<(i64, T)> {
    let first = list.partition_point(|e| e.0 <= from).saturating_sub(1);
    list.iter().skip(first).take_while(|e| e.0 < to).cloned().collect()
}

impl Kept {
    fn forget(&mut self, before: i64) {
        fn cut<T>(list: &mut VecDeque<(i64, T)>, before: i64) {
            // The last one before is what still counts.
            list.drain(..list.partition_point(|e| e.0 < before).saturating_sub(1));
        }
        cut(&mut self.points, before);
        cut(&mut self.sticks, before);
        cut(&mut self.songs, before);
        // A key that is held since then stays.
        let old = self.keys.partition_point(|e| e.0 < before);
        let mut held: Vec<(i64, u16, bool)> = vec![];
        for e in self.keys.drain(..old) {
            held.retain(|h| h.1 != e.1);
            if e.2 {
                held.push(e);
            }
        }
        held.into_iter().rev().for_each(|e| self.keys.push_front(e));
        for r in self.cameras.values_mut() {
            while r.done.front().is_some_and(|c| c.1.last().is_none_or(|s| s.0 < before)) {
                r.done.pop_front();
            }
        }
        self.cameras.retain(|_, r| !r.done.is_empty() || !r.shots.is_empty());
    }
}

/// Where the tape of a clip is.
pub fn file(clip: &Path) -> PathBuf {
    let name = clip.file_name().unwrap_or_default().to_string_lossy().into_owned();
    clip.with_file_name("studio-data").join(format!("{name}.tape"))
}

/// Writes the tape for a clip of this screen that shows the time from `from` to `to`, if it needs one.
pub fn save(clip: &Path, screen: u32, from: i64, to: i64) -> std::io::Result<()> {
    // shortcut: layers that were changed during a recording count as they are at its end; keep each
    // set with its time if the editor should show the changes.
    let layers: Vec<Layer> = apart().into_iter().filter(|l| l.screen == screen).collect();
    let Some(live) = LIVE.lock().unwrap().upgrade().filter(|_| !layers.is_empty()) else { return Ok(()) };
    let has = |kind: Kind| layers.iter().any(|l| l.kind == kind);
    let mut wanted: Vec<u16> = layers.iter().flat_map(paint::codes).collect();
    if has(Kind::Figure) {
        wanted.extend(paint::CLICKS.iter().chain([&ANY]));
    }
    let time = |t: i64| ((t - from).max(0) as f64 / 1e4).round() / 1e3;
    let (keys, points, sticks, songs, reels) = {
        let k = live.0.lock().unwrap();
        // Held since before the clip: down from its beginning.
        let held = k.keys.iter().take_while(|e| e.0 < to).filter(|e| wanted.contains(&e.1));
        let keys: Vec<Value> = held.map(|e| json!([time(e.0), e.1, e.2])).collect();
        let points = if has(Kind::Figure) { part(&k.points, from, to) } else { vec![] };
        let sticks = if has(Kind::Pad) { part(&k.sticks, from, to) } else { vec![] };
        let songs = if has(Kind::Music) { part(&k.songs, from, to) } else { vec![] };
        let mut reels = vec![];
        for (name, r) in k.cameras.iter().filter(|c| layers.iter().any(|l| l.kind == Kind::Camera && l.text == *c.0)) {
            let mut all: Vec<(Arc<Data>, Shots)> = r.done.iter().cloned().collect();
            all.push((Arc::new(Data::Memory(r.bytes.clone())), r.shots.clone()));
            reels.push((name.clone(), all));
        }
        (keys, points, sticks, songs, reels)
    };
    // First the lengths of everything, which the beginning of the file has to say.
    let mut at = 0u64;
    let mut covers: Vec<(Arc<Pixels>, Vec<u8>, u64)> = vec![];
    let songs: Vec<Value> = songs
        .iter()
        .map(|(t, s)| {
            let Some(s) = s else { return json!([time(*t)]) };
            let cover = s.cover.as_ref().and_then(|p| {
                if !covers.iter().any(|c| Arc::ptr_eq(&c.0, p)) {
                    let j = jpeg(p, 640).ok()?;
                    let len = j.len() as u64;
                    covers.push((p.clone(), j, at));
                    at += len;
                }
                covers.iter().find(|c| Arc::ptr_eq(&c.0, p)).map(|c| json!([c.2, c.1.len()]))
            });
            let was = s.at + if s.playing { (from - t).max(0) as f64 / 1e7 } else { 0.0 };
            json!([time(*t), s.title, s.artist, s.playing, was, s.length, s.tint, cover])
        })
        .collect();
    let mut cameras = serde_json::Map::new();
    let mut pieces: Vec<(Arc<Data>, usize, usize)> = vec![];
    for (name, all) in &reels {
        let mut list: Vec<Value> = vec![];
        for (data, shots) in all {
            // Those a moment before the clip are there so that it does not begin without a picture.
            let mine: Vec<_> = shots.iter().filter(|s| s.0 >= from - SECOND / 2 && s.0 < to).collect();
            let (Some(first), Some(last)) = (mine.first(), mine.last()) else { continue };
            list.extend(mine.iter().map(|s| json!([time(s.0), at + (s.1 - first.1) as u64, s.2])));
            pieces.push((data.clone(), first.1, last.1 + last.2));
            at += (last.1 + last.2 - first.1) as u64;
        }
        cameras.insert(name.clone(), list.into());
    }
    let points: Vec<Value> = points.iter().map(|(t, p)| json!([time(*t), p[0], p[1], p[2]])).collect();
    let sticks: Vec<Value> = sticks.iter().map(|(t, a)| json!([time(*t), a.map(|a| (a as f64 * 100.0).round() / 100.0)])).collect();
    let head = json!({
        "layers": studio::write(&layers), "wall": wall() - (now() - from),
        "keys": keys, "points": points, "sticks": sticks, "songs": songs, "cameras": cameras,
    });
    let head = head.to_string();
    let path = file(clip);
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let part = path.with_extension("part");
    let write = || {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&part)?);
        out.write_all(SIGN)?;
        out.write_all(&(head.len() as u32).to_le_bytes())?;
        out.write_all(head.as_bytes())?;
        for c in &covers {
            out.write_all(&c.1)?;
        }
        for (data, a, b) in &pieces {
            out.write_all(&data.read()?[*a..*b])?;
        }
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&part, &path)
    };
    write().inspect_err(|_| _ = std::fs::remove_file(&part))
}

// ---- Afterwards ----

/// The life of the layers of one clip, by its seconds.
#[derive(Default)]
pub struct Tape {
    /// As they were in the studio.
    pub layers: Vec<Layer>,
    /// The local time at the clip's beginning.
    pub wall: i64,
    keys: HashMap<u16, Vec<(f64, bool)>>,
    points: Vec<(f64, [f32; 3])>,
    sticks: Vec<(f64, [f32; 6])>,
    songs: Vec<(f64, Option<Song>)>,
    cameras: HashMap<String, Vec<(f64, u64, usize)>>,
    file: Option<std::fs::File>,
    /// Where the pictures begin in the file.
    from: u64,
}

fn last<T>(list: &[(f64, T)], t: f64) -> Option<&(f64, T)> {
    list.get(list.partition_point(|e| e.0 <= t).checked_sub(1)?)
}

impl Tape {
    /// Nothing but these buttons held and these sticks.
    #[cfg(test)]
    pub fn still(held: &[u16], sticks: [f32; 6]) -> Tape {
        let keys = held.iter().map(|k| (*k, vec![(0.0, true)])).collect();
        Tape { keys, sticks: vec![(0.0, sticks)], ..Tape::default() }
    }

    /// Nothing if the clip has none, or none that can be read.
    pub fn load(clip: &Path) -> Option<Arc<Tape>> {
        let path = file(clip);
        let file = std::fs::File::open(&path).ok()?;
        let read = Tape::read(file);
        if read.is_none() {
            crate::log(&format!("{}: not a tape", path.display()));
        }
        read.map(Arc::new)
    }

    fn read(file: std::fs::File) -> Option<Tape> {
        let mut head = [0u8; 12];
        let size = file.metadata().ok()?.len();
        (file.seek_read(&mut head, 0).ok()? == 12 && head[..8] == *SIGN).then_some(())?;
        let len = u32::from_le_bytes([head[8], head[9], head[10], head[11]]) as u64;
        (12 + len <= size).then_some(())?;
        let mut tape = Tape { from: 12 + len, file: Some(file), ..Tape::default() };
        let text = tape.bytes(0, len as usize, 12)?;
        let v: Value = serde_json::from_slice(&text).ok()?;
        tape.layers = studio::read(v["layers"].as_str()?)?;
        tape.wall = v["wall"].as_i64()?;
        for k in v["keys"].as_array()? {
            tape.keys.entry(k[1].as_u64()? as u16).or_default().push((k[0].as_f64()?, k[2].as_bool()?));
        }
        let float = |v: &Value| v.as_f64().map(|v| v as f32);
        for p in v["points"].as_array()? {
            tape.points.push((p[0].as_f64()?, [float(&p[1])?, float(&p[2])?, float(&p[3])?]));
        }
        // Not there before 1.8.
        for s in v["sticks"].as_array().into_iter().flatten() {
            let axes: Option<Vec<f32>> = s[1].as_array()?.iter().map(float).collect();
            tape.sticks.push((s[0].as_f64()?, axes?.try_into().ok()?));
        }
        let mut covers: HashMap<u64, Option<Arc<Pixels>>> = HashMap::new();
        for s in v["songs"].as_array()? {
            let t = s[0].as_f64()?;
            let Some(title) = s[1].as_str() else {
                tape.songs.push((t, None));
                continue;
            };
            let cover = s[7][0].as_u64().zip(s[7][1].as_u64()).and_then(|(at, len)| {
                let made = || decode(&tape.bytes(at, len as usize, tape.from)?, 640, &GUID_WICPixelFormat32bppBGR).ok().map(solid);
                covers.entry(at).or_insert_with(made).clone()
            });
            let tint = [float(&s[6][0])?, float(&s[6][1])?, float(&s[6][2])?];
            let song = Song::new(title, s[2].as_str()?, s[3].as_bool()?, (s[4].as_f64()?, s[5].as_f64()?), cover, tint);
            tape.songs.push((t, Some(song)));
        }
        for (name, list) in v["cameras"].as_object()? {
            let one = |s: &Value| Some((s[0].as_f64()?, s[1].as_u64()?, s[2].as_u64()? as usize));
            tape.cameras.insert(name.clone(), list.as_array()?.iter().map(one).collect::<Option<_>>()?);
        }
        Some(tape)
    }

    fn bytes(&self, at: u64, len: usize, from: u64) -> Option<Vec<u8>> {
        let file = self.file.as_ref()?;
        // Never more than the file has, whatever it says.
        (from + at + len as u64 <= file.metadata().ok()?.len()).then_some(())?;
        let mut out = vec![0; len];
        let mut have = 0;
        while have < len {
            match file.seek_read(&mut out[have..], from + at + have as u64).ok()? {
                0 => return None,
                n => have += n,
            }
        }
        Some(out)
    }

    pub fn down(&self, code: u16, t: f64) -> bool {
        self.keys.get(&code).and_then(|k| last(k, t)).is_some_and(|k| k.1)
    }

    /// Voice and mouse.
    pub fn point(&self, t: f64) -> [f32; 3] {
        last(&self.points, t).map_or([0.0; 3], |p| p.1)
    }

    pub fn sticks(&self, t: f64) -> [f32; 6] {
        last(&self.sticks, t).map_or([0.0; 6], |p| p.1)
    }

    pub fn song(&self, t: f64) -> Option<Song> {
        let (since, song) = last(&self.songs, t)?;
        Some(song.as_ref()?.later(t - since))
    }

    /// The number of the camera's picture at this time, or of its first one.
    pub fn shot(&self, camera: &str, t: f64) -> Option<usize> {
        let list = self.cameras.get(camera).filter(|l| !l.is_empty())?;
        Some(list.partition_point(|s| s.0 <= t).saturating_sub(1))
    }

    pub fn picture(&self, camera: &str, shot: usize) -> Option<Pixels> {
        let (_, at, len) = *self.cameras.get(camera)?.get(shot)?;
        decode(&self.bytes(at, len, self.from)?, SHOT, &GUID_WICPixelFormat32bppBGR).ok()
    }
}

/// Pictures without transparency leave the fourth byte empty.
fn solid(mut p: Pixels) -> Arc<Pixels> {
    p.2.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    Arc::new(p)
}

/// Tapes whose clips are gone go to the recycle bin.
pub fn tidy(folder: &Path) {
    let dir = file(&folder.join("x.mp4")).with_file_name("");
    let mut gone = vec![];
    for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name.ends_with(".part") {
            let _ = std::fs::remove_file(f.path());
        } else if name.strip_suffix(".tape").is_some_and(|n| !folder.join(n).exists()) {
            gone.push(f.path());
        }
    }
    crate::ui::recycle(&gone);
    let _ = std::fs::remove_dir(&dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_that_are_held_are_remembered() {
        let mut k = Kept { keys: vec![(1, 65, true), (2, 66, true), (3, 66, false), (9, 67, true)].into(), ..Kept::default() };
        k.points = vec![(1, [0.1; 3]), (4, [0.4; 3]), (8, [0.8; 3])].into();
        k.forget(5);
        assert_eq!(k.keys, [(1, 65, true), (9, 67, true)]);
        assert_eq!(k.points, [(4, [0.4; 3]), (8, [0.8; 3])]);
        assert_eq!(part(&k.points, 6, 9), [(4, [0.4; 3]), (8, [0.8; 3])]);
    }

    #[test]
    fn a_tape_comes_back_as_it_was() {
        let _ = wasapi::initialize_mta().ok();
        let dir = std::env::temp_dir().join(format!("recorder-tape-{}", now()));
        let clip = dir.join("a_screen1.mp4");
        std::fs::create_dir_all(&dir).unwrap();
        let layers = [(Kind::Keys, 1), (Kind::Camera, 1), (Kind::Music, 1), (Kind::Keys, 2), (Kind::Blur, 1), (Kind::Pad, 1)];
        let layers = layers.map(|(k, s)| Layer::new(s, k, "")).to_vec();
        let cfg = crate::config::Config { layers, layers_apart: true, ..Default::default() };
        studio::set(&cfg);
        let t = now();
        let shot = |c: u8| jpeg(&(32, 16, [c, 0, 0, 255].repeat(32 * 16)), 960).unwrap();
        let (a, b) = (shot(10), shot(250));
        let (n, m) = (a.len(), b.len());
        let reel = Reel {
            done: [(Arc::new(Data::Memory(a)), vec![(t + SECOND, 0, n)])].into(),
            bytes: b,
            shots: vec![(t + 2 * SECOND, 0, m)],
            seen: 2,
        };
        let song = Song::new("a", "b", true, (5.0, 60.0), Some(Arc::new((8, 8, vec![200; 256]))), [0.5; 3]);
        let live = Arc::new(Live(Mutex::new(Kept {
            keys: vec![(t - SECOND, 0x57, true), (t + 3 * SECOND, 0x57, false)].into(),
            sticks: vec![(t - SECOND, [0.0; 6]), (t + 2 * SECOND, [1.0, -0.5, 0.0, 0.0, 0.25, 0.0])].into(),
            songs: vec![(t + SECOND, Some(song))].into(),
            cameras: [(String::new(), reel)].into(),
            ..Kept::default()
        })));
        *LIVE.lock().unwrap() = Arc::downgrade(&live);
        save(&clip, 1, t, t + 4 * SECOND).unwrap();
        // Another screen without such layers gets no file.
        save(&dir.join("b.mp4"), 3, t, t + SECOND).unwrap();
        assert!(!file(&dir.join("b.mp4")).exists());
        let tape = Tape::load(&clip).unwrap();
        assert_eq!(tape.layers.iter().map(|l| l.kind).collect::<Vec<_>>(), [Kind::Keys, Kind::Camera, Kind::Music, Kind::Pad]);
        assert_eq!([1.0, 2.5].map(|t| tape.sticks(t)), [[0.0; 6], [1.0, -0.5, 0.0, 0.0, 0.25, 0.0]]);
        assert_eq!([0.0, 2.9, 3.1].map(|t| tape.down(0x57, t)), [true, true, false]);
        assert_eq!([0.0, 1.5, 9.0].map(|t| tape.shot("", t)), [Some(0), Some(0), Some(1)]);
        assert!(tape.picture("", 1).unwrap().2[0] > 200 && tape.picture("", 0).unwrap().2[0] < 40);
        assert!(tape.song(0.5).is_none());
        let song = tape.song(3.0).unwrap();
        // It goes on by the clip's time.
        assert!(song.title == "a" && song.cover.is_some());
        assert!((song.at() - tape.song(1.0).unwrap().at() - 2.0).abs() < 0.1);
        std::fs::write(file(&clip), b"RECTAPE1\xff\xff\xff\x7f").unwrap();
        assert!(Tape::load(&clip).is_none());
        drop(tape);
        studio::set(&Default::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
