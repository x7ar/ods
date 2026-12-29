//! The editor's slow work, away from its window: the shape of the sound, cleaning the microphone,
//! and exporting, which ffmpeg does.
use crate::editor::page::Text;
use crate::editor::player::{Decoder, Sound};
use crate::studio::Layer;
use crate::studio::paint::{Place, Sheet};
use crate::studio::tape::Tape;
use crate::ui::gfx::{Rect, offscreen};
use crate::ui::pictures::{Pixels, decode};
use crate::{beside_program, ui};
use nnnoiseless::DenoiseState;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, OnceLock, Weak};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

static EXPORTING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
type Res<T> = Result<T, String>;

/// A new place for the working files of one opened recording.
pub fn new_dir() -> Res<PathBuf> {
    let dir = beside_program("edit-cache").join(crate::record::audio::now().to_string());
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn spawn(program: &str, args: &[String], dir: &Path) -> Res<Child> {
    // ffmpeg must not outlive this program, however it ends.
    static JOB: OnceLock<isize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, None) else { return 0 };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as _, size_of_val(&info) as u32);
        job.0 as isize
    });
    let child = Command::new(program)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags((CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS).0)
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    let _ = unsafe { AssignProcessToJobObject(HANDLE(job as _), HANDLE(child.as_raw_handle())) };
    Ok(child)
}

/// Writes what a program reads while it runs.
type Feed = Box<dyn FnOnce(ChildStdin) + Send>;

/// Runs to the end, passing each line of output on; the callback returns false to stop.
fn run(program: &str, args: &[String], dir: &Path, feed: Option<Feed>, mut line: impl FnMut(&str) -> bool) -> Res<()> {
    let mut child = spawn(program, args, dir)?;
    if let (Some(to), Some(feed)) = (child.stdin.take(), feed) {
        // It ends by itself: once the program is gone, writing fails.
        std::thread::spawn(move || feed(to));
    }
    let mut err = child.stderr.take().ok_or("stderr")?;
    let errors = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
        String::from_utf8_lossy(&b).trim().to_string()
    });
    for l in BufReader::new(child.stdout.take().ok_or("stdout")?).lines().map_while(Result::ok) {
        if !line(&l) {
            let _ = child.kill();
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let text = errors.join().unwrap_or_default();
    if status.success() { Ok(()) } else { Err(text.lines().last().unwrap_or("ffmpeg").to_string()) }
}

pub fn ffmpeg(args: Vec<String>, dir: &Path, line: impl FnMut(&str) -> bool) -> Res<()> {
    fed(args, dir, None, line)
}

fn fed(args: Vec<String>, dir: &Path, feed: Option<Feed>, line: impl FnMut(&str) -> bool) -> Res<()> {
    let start = ["-hide_banner", "-v", "error", "-y"].map(String::from);
    run("ffmpeg", &[start.as_slice(), &args].concat(), dir, feed, line)
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}

/// Deletes the working files, which are all copies. Anything still in use stays until next time.
pub fn tidy() {
    if !busy() {
        let _ = std::fs::remove_dir_all(beside_program("edit-cache"));
    }
}

/// Deletes what an export left behind when the program was closed in the middle of it.
pub fn leftovers(folder: &Path) {
    for f in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        let ours = name.strip_suffix(".mp4.part").and_then(|n| n.rsplit_once("_edit"));
        if ours.is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// How many loudness values a second has.
pub const PEAKS: f64 = 50.0;

/// Measures how loud a track is all along and hands the values over as they come.
pub fn peaks(sound: Sound, seconds: f64, mut give: impl FnMut(Vec<u8>) + Send + 'static) {
    std::thread::spawn(move || {
        let _ = wasapi::initialize_mta().ok();
        let Ok(mut d) = Decoder::open(&sound) else { return };
        let step = 48000.0 / PEAKS;
        let mut out = vec![0u8; (seconds * PEAKS) as usize + 1];
        let mut shown = 0;
        while let Some((at, samples)) = d.next() {
            let mut last = 0;
            for (i, f) in samples.as_chunks::<2>().0.iter().enumerate() {
                let loud = (f[0].abs().max(f[1].abs()).min(1.0).sqrt() * 255.0) as u8;
                last = ((at + i as i64).max(0) as f64 / step) as usize;
                if let Some(o) = out.get_mut(last) {
                    *o = loud.max(*o);
                }
            }
            // A long recording appears piece by piece.
            if last > shown + PEAKS as usize * 600 {
                shown = last;
                give(out.clone());
            }
        }
        give(out);
    });
}

/// Hands over a small picture for every `step` seconds, until nobody has `wanted` open any more.
pub fn frames(file: PathBuf, dir: PathBuf, step: f64, wanted: Weak<()>, mut give: impl FnMut(Pixels) + Send + 'static) {
    const SIZE: (u32, u32) = (160, 90);
    std::thread::spawn(move || {
        // Only pictures that can be read by themselves: a hundred times faster, and exact enough.
        let filter = format!("fps=1/{step}:start_time=0,scale={0}:{1}:force_original_aspect_ratio=increase,crop={0}:{1}", SIZE.0, SIZE.1);
        let path = file.to_string_lossy();
        let args = ["-v", "error", "-threads", "2", "-skip_frame", "nokey", "-i", &path, "-an", "-vf", &filter];
        let Ok(mut child) = spawn("ffmpeg", &strings(&[&args[..], &["-f", "rawvideo", "-pix_fmt", "bgra", "-"]].concat()), &dir) else {
            return;
        };
        let Some(mut out) = child.stdout.take() else { return };
        let mut picture = vec![0u8; (SIZE.0 * SIZE.1 * 4) as usize];
        while wanted.strong_count() > 0 && out.read_exact(&mut picture).is_ok() {
            give((SIZE.0, SIZE.1, picture.clone()));
        }
        let _ = child.kill();
        let _ = child.wait();
    });
}

/// The pictures of a moving one, small and not more than a few seconds: its size, how long one is
/// shown, and all of them.
pub fn reel(file: &str) -> Option<(u32, u32, f32, Vec<Vec<u8>>)> {
    const FPS: u32 = 15;
    let _ = wasapi::initialize_mta().ok();
    let format = windows::Win32::Graphics::Imaging::GUID_WICPixelFormat32bppPBGRA;
    let (w, h, _) = decode(&std::fs::read(file).ok()?, 480, &format).ok()?;
    let filter = format!("fps={FPS},scale={w}:{h}:flags=lanczos,format=rgba,premultiply=inplace=1,format=bgra");
    let args = ["-v", "error", "-i", file, "-vf", &filter, "-t", "8", "-f", "rawvideo", "-"];
    let mut child = spawn("ffmpeg", &strings(&args), &beside_program("")).ok()?;
    let mut out = child.stdout.take()?;
    let mut list = vec![];
    let mut picture = vec![0u8; (w * h * 4) as usize];
    while out.read_exact(&mut picture).is_ok() {
        list.push(picture.clone());
    }
    let _ = child.wait();
    (!list.is_empty()).then_some((w, h, 1.0 / FPS as f32, list))
}

/// Makes `clean<track>.m4a`, the same sound without background noise.
pub fn clean(dir: PathBuf, sound: Sound, track: usize) {
    std::thread::spawn(move || {
        let error = denoise(&dir, &sound, track).err().inspect(|e| crate::log(&format!("clean microphone: {e}")));
        ui::later(move |u| u.cleaned(&dir, track, error));
    });
}

fn denoise(dir: &Path, (file, stream): &Sound, track: usize) -> Res<()> {
    const N: usize = DenoiseState::FRAME_SIZE;
    let io = |e: std::io::Error| e.to_string();
    let raw = ["-f", "f32le", "-ar", "48000", "-ac", "1"];
    let quiet = ["-hide_banner", "-v", "error", "-y"];
    let (path, map) = (file.to_string_lossy(), format!("0:a:{stream}"));
    let mut from = spawn("ffmpeg", &strings(&[&quiet[..], &["-i", &path, "-map", &map], &raw, &["-"]].concat()), dir)?;
    let part = format!("part{track}.m4a");
    let mut to = spawn("ffmpeg", &strings(&[&quiet[..], &raw, &["-i", "-", "-c:a", "aac", "-b:a", "160k", &part]].concat()), dir)?;
    let mut input = BufReader::new(from.stdout.take().ok_or("stdout")?);
    let mut output = std::io::BufWriter::new(to.stdin.take().ok_or("stdin")?);
    let mut state = DenoiseState::new();
    let (mut bytes, mut samples, mut cleaned) = ([0u8; N * 4], [0f32; N], [0f32; N]);
    let (mut first, mut ended) = (true, false);
    while !ended {
        let mut have = 0;
        while have < bytes.len() {
            match input.read(&mut bytes[have..]).map_err(io)? {
                0 => break,
                n => have += n,
            }
        }
        // The filter answers one frame late, so a silent frame goes in at the end to get the last one out.
        ended = have < bytes.len();
        bytes[have..].fill(0);
        for (s, b) in samples.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *s = f32::from_le_bytes(*b) * 32768.0;
        }
        state.process_frame(&mut cleaned, &samples);
        if !std::mem::take(&mut first) {
            for s in cleaned {
                output.write_all(&(s / 32768.0).to_le_bytes()).map_err(io)?;
            }
        }
    }
    drop(output.into_inner().map_err(|e| e.to_string())?);
    if !from.wait().map_err(io)?.success() || !to.wait().map_err(io)?.success() {
        return Err("ffmpeg".into());
    }
    std::fs::rename(dir.join(part), dir.join(format!("clean{track}.m4a"))).map_err(io)
}

#[derive(Clone)]
pub struct Job {
    pub file: PathBuf,
    pub dir: PathBuf,
    pub fps: u32,
    /// Of the finished picture.
    pub size: (u32, u32),
    /// The part of the recording's picture to show: width, height, left and top.
    pub crop: Option<[u32; 4]>,
    /// Make it small enough for a chat.
    pub small: bool,
    /// Nothing is cut or written on the picture, so it can be copied as it is.
    pub untouched: bool,
    /// Kept parts of the recording, in seconds.
    pub parts: Vec<(f64, f64)>,
    pub texts: Vec<Text>,
    /// What was arranged in the studio or added here, the one on top last, and what it reacts to.
    pub layers: Vec<Layer>,
    pub tape: Arc<Tape>,
    /// The sound stream in the recording that is the first track.
    pub first: usize,
    /// (volume, use the cleaned version) per track.
    pub tracks: Vec<(f32, bool)>,
}

/// The layers of a job as ffmpeg gets them: those that never change on one sheet in a file, and the
/// others on a second one that is drawn for every picture.
#[derive(Default)]
struct Sheets {
    /// From the lowest to the highest: whether it moves, and its places.
    all: Vec<(bool, Place)>,
    /// Their sizes: still and moving.
    size: [(u32, u32); 2],
    moving: Vec<Layer>,
}

impl Sheets {
    fn new(job: &Job) -> Res<Sheets> {
        let mut out = Sheets::default();
        let mut places = [vec![].into_iter(), vec![].into_iter()];
        for (k, moving) in [false, true].into_iter().enumerate() {
            let mine: Vec<Layer> = job.layers.iter().filter(|l| l.moves() == moving).cloned().collect();
            if mine.is_empty() {
                continue;
            }
            let work = || -> windows::core::Result<_> {
                let (mut sheet, places) = Sheet::new(&mine, &job.tape, job.size)?;
                Ok((sheet.size, places, if moving { vec![] } else { sheet.draw(0.0)? }))
            };
            let (size, at, pixels) = work().map_err(|e| e.message())?;
            if !moving {
                std::fs::write(job.dir.join("still.bgra"), plain(pixels)).map_err(|e| e.to_string())?;
            } else if at.iter().any(Option::is_some) {
                out.moving = mine;
            }
            (out.size[k], places[k]) = (size, at.into_iter());
        }
        out.all = job.layers.iter().filter_map(|l| Some((l.moves(), places[l.moves() as usize].next()??))).collect();
        Ok(out)
    }

    /// Draws what moves for one kept part of the recording.
    fn feed(&self, job: &Job, (a, b): (f64, f64)) -> Option<Feed> {
        if self.moving.is_empty() {
            return None;
        }
        let (layers, tape, video, fps) = (self.moving.clone(), job.tape.clone(), job.size, job.fps as f64);
        Some(Box::new(move |mut to| {
            let _ = wasapi::initialize_mta().ok();
            let mut work = || -> windows::core::Result<()> {
                let (mut sheet, _) = Sheet::new(&layers, &tape, video)?;
                for i in 0..((b - a) * fps).ceil() as u32 + 2 {
                    if to.write_all(&plain(sheet.draw(a + i as f64 / fps)?)).is_err() {
                        break;
                    }
                }
                Ok(())
            };
            if let Err(e) = work() {
                crate::log(&format!("layers: {e}"));
            }
        }))
    }
}

impl Job {
    /// Whole frames, so picture and sound of every part are equally long.
    fn snap(&mut self) {
        let fps = self.fps as f64;
        let snap = |s: &mut f64| *s = (*s * fps).round() / fps;
        self.parts.iter_mut().for_each(|p| (snap(&mut p.0), snap(&mut p.1)).0);
        self.texts.iter_mut().for_each(|t| (snap(&mut t.a), snap(&mut t.b)).0);
        self.parts.retain(|p| p.1 > p.0);
    }
}

/// Writes one text as a picture of the video's size, which ffmpeg lays over it.
fn picture(path: &Path, t: &Text, (w, h): (u32, u32)) -> Res<()> {
    let draw = |c: &crate::ui::gfx::Canvas| _ = t.draw(c, Rect::new(0.0, 0.0, w as f32, h as f32));
    let pixels = offscreen(w, h, 1.0, draw, |_, p| p.to_vec()).map_err(|e| e.message())?;
    std::fs::write(path, plain(pixels)).map_err(|e| e.to_string())
}

/// Direct2D multiplies colours by their alpha; ffmpeg gets them wrong like that and right without.
fn plain(mut pixels: Vec<u8>) -> Vec<u8> {
    for p in pixels.as_chunks_mut::<4>().0.iter_mut().filter(|p| !matches!(p[3], 0 | 255)) {
        let a = p[3] as u32;
        (0..3).for_each(|i| p[i] = (p[i] as u32 * 255 / a).min(255) as u8);
    }
    pixels
}

/// How to write the video on this computer: with its graphics card if possible, else its processor.
fn encoder(dir: &Path) -> &'static [&'static str] {
    static FOUND: OnceLock<&[&str]> = OnceLock::new();
    const SLOW: &[&str] = &["libx264", "-preset", "veryfast", "-crf", "20"];
    const CARDS: [&[&str]; 3] = [
        &["h264_nvenc", "-preset", "p5", "-rc", "vbr", "-cq", "21", "-b:v", "0"],
        &["h264_amf", "-quality", "quality", "-rc", "cqp", "-qp_i", "21", "-qp_p", "21"],
        &["h264_qsv", "-global_quality", "21"],
    ];
    let works = |e: &[&str]| {
        let test = [&["-f", "lavfi", "-i", "color=s=640x360:d=0.1", "-pix_fmt", "nv12", "-c:v"], e, &["-f", "null", "-"]];
        ffmpeg(strings(&test.concat()), dir, |_| true).is_ok()
    };
    FOUND.get_or_init(|| CARDS.into_iter().find(|e| works(e)).unwrap_or(SLOW))
}

/// ffmpeg arguments for one kept part. `last` is the finished file; otherwise a piece to be joined.
fn part_args(job: &Job, sheets: &Sheets, encoder: &[&str], input: &str, (a, b): (f64, f64), out: &str, last: bool) -> Vec<String> {
    let copy = job.untouched && last;
    let start = format!("{a:.6}");
    let mut args = Vec::new();
    if !copy {
        args.extend(strings(&["-hwaccel", "auto"]));
    }
    args.extend(strings(&["-ss", &start, "-i", input]));
    let mut inputs = 1;
    let mut sounds = Vec::new();
    for (i, (_, clean)) in job.tracks.iter().enumerate() {
        if *clean {
            args.extend(strings(&["-ss", &start, "-i", &format!("clean{i}.m4a")]));
            sounds.push(format!("[{inputs}:a]"));
            inputs += 1;
        } else {
            sounds.push(format!("[0:a:{}]", job.first + i));
        }
    }
    let mut filters = Vec::new();
    let mut picture = "0:v".to_string();
    if !copy {
        // A still screen has few frames, so fill the gaps up to the very end of the part.
        let crop = job.crop.map_or(String::new(), |[w, h, x, y]| {
            format!(",crop={w}:{h}:{x}:{y},scale={}:{}:flags=lanczos,setsar=1", job.size.0, job.size.1)
        });
        filters.push(format!("[0:v]fps={}:start_time=0,tpad=stop_mode=clone:stop_duration=1{crop}[v]", job.fps));
        picture = "[v]".into();
        let raw = |(w, h): (u32, u32)| strings(&["-f", "rawvideo", "-pixel_format", "bgra", "-video_size", &format!("{w}x{h}")]);
        // Every layer is cut out of its sheet, and then they go over the picture in their order.
        for (k, moving) in [false, true].into_iter().enumerate() {
            let count = sheets.all.iter().filter(|l| l.0 == moving).count();
            if count == 0 {
                continue;
            }
            args.extend(raw(sheets.size[k]));
            if moving {
                args.extend(strings(&["-framerate", &job.fps.to_string(), "-i", "pipe:0"]));
            } else {
                args.extend(strings(&["-i", "still.bgra"]));
            }
            let names: String = (0..count).map(|i| format!("[s{k}_{i}]")).collect();
            filters.push(format!("[{inputs}:v]scale=out_color_matrix=bt709,format=yuva420p,split={count}{names}"));
            inputs += 1;
        }
        let mut next = [0, 0];
        for (z, (moving, Place { sheet, size, video })) in sheets.all.iter().enumerate() {
            let k = *moving as usize;
            filters.push(format!("[s{k}_{}]crop={}:{}:{}:{}[c{z}]", next[k], size.0, size.1, sheet.0, sheet.1));
            filters.push(format!("{picture}[c{z}]overlay={}:{}[l{z}]", video.0, video.1));
            picture = format!("[l{z}]");
            next[k] += 1;
        }
        for (i, Text { a: from, b: to, .. }) in job.texts.iter().enumerate().filter(|(_, t)| t.a < b && t.b > a) {
            args.extend(raw(job.size));
            args.extend(strings(&["-i", &format!("text{i}.bgra")]));
            filters.push(format!("[{inputs}:v]scale=out_color_matrix=bt709,format=yuva420p[p{i}]"));
            filters.push(format!("{picture}[p{i}]overlay=enable='gte(t,{:.6})*lt(t,{:.6})'[t{i}]", from - a, to - a));
            picture = format!("[t{i}]");
            inputs += 1;
        }
    }
    let count = job.tracks.len();
    for (i, (volume, _)) in job.tracks.iter().enumerate() {
        filters.push(format!("{}volume={volume:.3},apad[a{i}]", sounds[i]));
    }
    if count > 0 {
        let all: String = (0..count).map(|i| format!("[a{i}]")).collect();
        filters.push(format!("{all}amix=inputs={count}:normalize=0,alimiter=limit=0.97:level=disabled:latency=1[a]"));
    }
    if !filters.is_empty() {
        args.extend(strings(&["-filter_complex", &filters.join(";")]));
    }
    args.extend(strings(&["-map", &picture]));
    if count > 0 {
        args.extend(strings(&["-map", "[a]", "-ar", "48000"]));
        // Pieces keep plain sound: joining compressed sound leaves a click at every cut.
        args.extend(strings(if last { &["-c:a", "aac", "-b:a", "192k"] } else { &["-c:a", "pcm_s16le"] }));
    }
    if copy {
        args.extend(strings(&["-c:v", "copy"]));
    } else {
        args.extend(strings(&[&["-c:v"], encoder, &["-bf", "0", "-pix_fmt", "nv12"]].concat()));
    }
    args.extend(strings(&["-t", &format!("{:.6}", b - a), "-progress", "pipe:1", "-f", if last { "mp4" } else { "mov" }]));
    if last && !copy {
        args.extend(strings(&["-movflags", "+faststart"]));
    }
    args.push(out.into());
    args
}

/// What everyone can send on Discord is 20 MB since August 2026. This stays a little below it.
const CHAT_SIZE: u64 = 19_500_000;
/// Longer than this there is nothing left to see at that size.
pub const CHAT_SECONDS: f64 = 300.0;
/// Thousands of bits per second for the sound of a small video.
const CHAT_SOUND: f64 = 96.0;

/// For a small video this long: thousands of bits per second for the picture, its shorter side and
/// its frames per second. A smaller picture that is clear looks better than a large one in blocks.
fn small(seconds: f64) -> (f64, u32, u32) {
    let rate = (CHAT_SIZE as f64 * 8.0 / 1000.0 * 0.98 / seconds.max(1.0) - CHAT_SOUND).min(12_000.0);
    let looks = [(5000.0, 1080, 60), (2200.0, 720, 60), (1100.0, 720, 30), (500.0, 480, 30), (0.0, 360, 30)];
    let look = looks.into_iter().find(|l| rate >= l.0).unwrap_or(looks[4]);
    (rate, look.1, look.2)
}

/// Writes `from` again, small enough for a chat. Two passes put every bit where it is needed, which
/// a graphics card cannot do.
fn shrink(job: &Job, from: &str, to: &str, seconds: f64, progress: impl Fn(f32) + Copy) -> Res<()> {
    let (mut rate, side, fps) = small(seconds);
    let (w, h) = job.size;
    let part = (side as f64 / w.min(h).max(1) as f64).min(1.0);
    let [w, h] = [w, h].map(|v| (v as f64 * part / 2.0).round() as u32 * 2);
    let look = format!("fps={},scale={w}:{h}:flags=lanczos", fps.min(job.fps));
    for _ in 0..3 {
        for pass in 1..=2 {
            let (bits, n) = (format!("{rate:.0}k"), pass.to_string());
            let mut args = strings(&["-i", from, "-vf", &look, "-c:v", "libx264", "-preset", "medium", "-pix_fmt", "yuv420p"]);
            args.extend(strings(&["-b:v", &bits, "-pass", &n, "-passlogfile", "two", "-progress", "pipe:1"]));
            args.extend(strings(&if pass == 1 {
                vec!["-an", "-f", "null", "-"]
            } else {
                vec!["-c:a", "aac", "-b:a", "96k", "-ac", "2", "-movflags", "+faststart", "-f", "mp4", to]
            }));
            ffmpeg(args, &job.dir, |l| {
                if let Some(t) = time(l) {
                    // The first pass takes about a third of the work.
                    let done = (t / seconds).clamp(0.0, 1.0) as f32;
                    progress(if pass == 1 { done * 0.35 } else { 0.35 + done * 0.65 });
                }
                !CANCEL.load(SeqCst)
            })?;
        }
        let size = std::fs::metadata(to).map_err(|e| e.to_string())?.len();
        if size <= CHAT_SIZE || CANCEL.load(SeqCst) {
            return Ok(());
        }
        rate *= CHAT_SIZE as f64 / size as f64 * 0.95;
    }
    Err(crate::lang::tr("ما قدرت أصغّره لحد ديسكورد. قصّه أقصر.").into())
}

/// How far ffmpeg is, in seconds, if this line of its output says so.
fn time(line: &str) -> Option<f64> {
    line.strip_prefix("out_time_us=")?.parse::<f64>().ok().map(|us| us / 1e6)
}

/// True while an export runs; opening another recording would delete the files it reads.
pub fn busy() -> bool {
    EXPORTING.load(SeqCst)
}

pub fn cancel() {
    CANCEL.store(true, SeqCst);
}

/// Exports to a new file beside the recording and keeps the window informed.
pub fn export(mut job: Job) {
    if EXPORTING.swap(true, SeqCst) {
        return;
    }
    CANCEL.store(false, SeqCst);
    std::thread::spawn(move || {
        job.snap();
        let begin = std::time::Instant::now();
        crate::log(&format!("export of {} begins", job.file.display()));
        let result = render(&job);
        EXPORTING.store(false, SeqCst);
        let result = match result {
            Err(_) if CANCEL.load(SeqCst) => Err(None),
            Err(e) => {
                crate::log(&format!("export: {e}"));
                Err(Some(e))
            }
            Ok(name) => {
                crate::log(&format!("exported {name} in {:.1} s", begin.elapsed().as_secs_f32()));
                Ok(name)
            }
        };
        ui::later(move |u| u.exported(result, job.small));
    });
}

fn render(job: &Job) -> Res<String> {
    let (input, dir) = (&job.file, &job.dir);
    let folder = input.parent().filter(|_| input.is_file()).ok_or(crate::lang::tr("التسجيل مو موجود"))?;
    for (i, t) in job.texts.iter().enumerate() {
        picture(&dir.join(format!("text{i}.bgra")), t, job.size)?;
    }
    let sheets = Sheets::new(job)?;
    let stem = input.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let name = (1..).map(|n| format!("{stem}_edit{n}.mp4")).find(|n| !folder.join(n).exists()).ok_or("name")?;
    // Only a complete export gets the real name.
    let part = folder.join(format!("{name}.part"));
    // A small one is made from a good one.
    let full = if job.small { dir.join("full.mp4") } else { part.clone() };
    let (source, target) = (input.to_string_lossy().to_string(), full.to_string_lossy().to_string());
    let total: f64 = job.parts.iter().map(|(a, b)| b - a).sum();
    let mut before = 0.0;
    let progress = |before: f64| {
        move |l: &str| {
            if let Some(t) = time(l) {
                let part = ((before + t) / total).clamp(0.0, 1.0) as f32 * if job.small { 0.3 } else { 1.0 };
                ui::later(move |u| u.exporting(part));
            }
            !CANCEL.load(SeqCst)
        }
    };
    let encoder = if job.untouched && job.parts.len() == 1 { &[] } else { encoder(dir) };
    let mut work = || -> Res<()> {
        if let [only] = job.parts[..] {
            return fed(part_args(job, &sheets, encoder, &source, only, &target, true), dir, sheets.feed(job, only), progress(0.0));
        }
        let mut list = String::new();
        for (i, p) in job.parts.iter().enumerate() {
            let piece = format!("piece{i}.mov");
            fed(part_args(job, &sheets, encoder, &source, *p, &piece, false), dir, sheets.feed(job, *p), progress(before))?;
            list += &format!("file {piece}\n");
            before += p.1 - p.0;
        }
        std::fs::write(dir.join("list.txt"), list).map_err(|e| e.to_string())?;
        let mut args =
            strings(&["-f", "concat", "-i", "list.txt", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]);
        args.extend(strings(&["-progress", "pipe:1", "-f", "mp4", &target]));
        ffmpeg(args, dir, |_| !CANCEL.load(SeqCst))
    };
    let done = work();
    for i in 0..job.parts.len() {
        let _ = std::fs::remove_file(dir.join(format!("piece{i}.mov")));
    }
    let done = done.and_then(|_| {
        if !job.small || CANCEL.load(SeqCst) {
            return Ok(());
        }
        shrink(job, &target, &part.to_string_lossy(), total, |p| ui::later(move |u| u.exporting(0.3 + p * 0.7)))
    });
    if job.small {
        let _ = std::fs::remove_file(&full);
    }
    let done = done.and_then(|_| if CANCEL.load(SeqCst) { Err("cancel".into()) } else { Ok(()) });
    let done = done.and_then(|_| std::fs::rename(&part, folder.join(&name)).map_err(|e| e.to_string()));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map(|_| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_ones_fit() {
        for s in [0.5, 20.0, 60.0, 120.0, CHAT_SECONDS] {
            let (rate, ..) = small(s);
            assert!(rate > 300.0 && (rate + CHAT_SOUND) * 1000.0 / 8.0 * s <= CHAT_SIZE as f64, "{s}: {rate}");
        }
        assert_eq!([20.0, 60.0, 120.0, 200.0].map(|s| small(s).1), [1080, 720, 720, 480]);
    }

    #[test]
    fn builds_a_part() {
        let mut job = Job {
            file: "in.mp4".into(),
            dir: "".into(),
            fps: 60,
            size: (640, 360),
            crop: None,
            small: false,
            untouched: false,
            parts: vec![(0.0, 2.009), (3.0, 3.001), (5.0, 6.0)],
            texts: vec![Text::new(5.5, 9.0), Text::new(0.0, 1.0)],
            layers: vec![],
            tape: Arc::default(),
            first: 1,
            tracks: vec![(1.0, false), (0.5, true)],
        };
        job.snap();
        assert_eq!(job.parts, [(0.0, 121.0 / 60.0), (5.0, 6.0)]); // whole frames
        let none = Sheets::default();
        let args = part_args(&job, &none, &["x"], "in.mp4", (5.0, 6.0), "piece1.mov", false).join(" ");
        assert!(args.contains("[0:a:1]volume=1.000") && args.contains("-i clean1.m4a") && args.contains("[1:a]volume=0.500"));
        // Only the text visible in this part, at its time within the part.
        assert!(args.contains("640x360 -i text0.bgra") && !args.contains("text1.bgra") && args.contains("[2:v]scale"));
        assert!(args.contains("[v][p0]overlay=enable='gte(t,0.500000)*lt(t,4.000000)'[t0]") && args.contains("-map [t0]"));
        (job.crop, job.size) = (Some([202, 360, 100, 0]), (1080, 1920));
        let args = part_args(&job, &none, &["x"], "in.mp4", (5.0, 6.0), "piece1.mov", false).join(" ");
        assert!(args.contains(",crop=202:360:100:0,scale=1080:1920:") && args.contains("1080x1920 -i text0.bgra"));
    }

    /// Exports a made-up video with layers through ffmpeg, and looks at the colours that come out.
    #[test]
    fn layers_are_laid_over() {
        use crate::studio::Kind;
        let _ = wasapi::initialize_mta().ok();
        let dir = std::env::temp_dir().join(format!("recorder-layers-{}", crate::record::audio::now()));
        std::fs::create_dir_all(&dir).unwrap();
        let grey = ["-f", "lavfi", "-i", "color=c=0x505050:s=640x360:r=30:d=2", "-pix_fmt", "yuv420p", "-c:v", "libx264"];
        ffmpeg(strings(&[&grey[..], &["-colorspace", "bt709", "in.mp4"]].concat()), &dir, |_| true).unwrap();
        let shape = |x: f32, ink: u32| Layer { x, size: 0.2, ink, ..Layer::new(1, Kind::Shape, "") };
        // The clock moves and lies between the two others.
        let clock = Layer { x: 0.5, y: 0.5, size: 0.2, style: 1, ink: 3, ..Layer::new(1, Kind::Clock, "") };
        let half = Layer { alpha: 0.5, ..shape(0.8, 0) };
        let job = Job {
            file: dir.join("in.mp4"),
            dir: dir.clone(),
            fps: 30,
            size: (640, 360),
            crop: None,
            small: false,
            untouched: false,
            parts: vec![(0.5, 1.5)],
            texts: vec![],
            layers: vec![shape(0.2, 3), clock, half],
            tape: Arc::default(),
            first: 0,
            tracks: vec![],
        };
        let sheets = Sheets::new(&job).unwrap();
        assert_eq!(sheets.all.iter().map(|l| l.0).collect::<Vec<_>>(), [false, true, false]);
        let source = job.file.to_string_lossy();
        let args = part_args(&job, &sheets, &["libx264", "-qp", "1"], &source, job.parts[0], "out.mp4", true);
        fed(args, &dir, sheets.feed(&job, job.parts[0]), |_| true).unwrap();
        ffmpeg(
            strings(&["-i", "out.mp4", "-vf", "scale=in_color_matrix=bt709", "-pix_fmt", "bgra", "-f", "rawvideo", "out.raw"]),
            &dir,
            |_| true,
        )
        .unwrap();
        let raw = std::fs::read(dir.join("out.raw")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(raw.len(), 30 * 640 * 360 * 4);
        let ink = crate::studio::INKS[3];
        let [b, g, r, _] = ink.to_le_bytes();
        for picture in [0, 29] {
            let at = |x: usize, y: usize| <[u8; 3]>::try_from(&raw[(picture * 640 * 360 + y * 640 + x) * 4..][..3]).unwrap();
            let close = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 6);
            assert!(close(at(128, 180), [b, g, r]), "{:?}", at(128, 180));
            assert!(close(at(512, 180), [0xa8; 3]), "{:?}", at(512, 180));
            assert!(close(at(320, 20), [0x50; 3]), "{:?}", at(320, 20));
            // The dark box behind the time.
            assert!(at(320, 150)[1] < 0x40 || at(320, 150)[1] > 0x90);
        }
    }
}
