//! One thread per captured screen: receives the encoder's stream, keeps the last minutes of it for
//! instant replays, and writes recordings. Both use the same encoded picture and sound, so a
//! replay costs nothing beyond its storage.
use crate::record::audio::{now, track_names};
use crate::record::codec::Picture;
use crate::record::mp4::{Fragment, Header, Mp4File, Splitter};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Instant;

const SECOND: i64 = 10_000_000;

/// Times are those of `audio::now`.
pub enum Cmd {
    /// Encoded data and its position in the stream.
    Bytes(u64, Vec<u8>),
    /// One picture, if the encoded data has only sound.
    Picture(Picture),
    /// When the stream began.
    Origin(i64),
    /// Records into a file from the first key frame after this time.
    Record(PathBuf, i64),
    StopRecord(i64),
    /// Saves this many of the last seconds, as they were at this time.
    Save(PathBuf, u32, i64),
    /// How many seconds to keep for replays.
    Keep(u32),
    End,
}

pub enum Event {
    Saved(Result<PathBuf, String>),
    /// Recording or keeping replays stopped working.
    Trouble(String),
}

pub enum Data {
    Memory(Vec<u8>),
    Disk(PathBuf),
}

impl Data {
    pub fn read(&self) -> std::io::Result<std::borrow::Cow<'_, [u8]>> {
        Ok(match self {
            Data::Memory(d) => d.as_slice().into(),
            Data::Disk(p) => std::fs::read(p)?.into(),
        })
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        if let Data::Disk(p) = self {
            let _ = std::fs::remove_file(p);
        }
    }
}

type Piece = Arc<(Fragment, Data)>;

/// How much replay there is right now.
#[derive(Default)]
pub struct Kept {
    /// In 100 ns.
    pub time: AtomicI64,
    pub bytes: AtomicU64,
}

/// Where the last minutes wait, unless they are kept in memory.
pub fn cache(folder: &Path) -> PathBuf {
    folder.join("replay-cache")
}

/// Removes what a crash left behind.
pub fn tidy(folder: &Path) {
    let dir = cache(folder);
    for f in std::fs::read_dir(&dir).into_iter().flatten().flatten().filter(|f| f.path().extension().is_some_and(|x| x == "bin")) {
        let _ = std::fs::remove_file(f.path());
    }
    let _ = std::fs::remove_dir(&dir);
}

/// The first fragment of a clip that covers everything since `from`. It must begin with a key frame.
fn first(ring: &VecDeque<Piece>, from: i64) -> usize {
    ring.iter().rposition(|f| f.0.key && f.0.start <= from).or(ring.iter().position(|f| f.0.key)).unwrap_or(0)
}

fn write(path: &Path, header: Arc<Header>, names: Vec<String>, list: &[Piece]) -> std::io::Result<()> {
    let part = path.with_extension("part");
    let save = || {
        let mut file = Mp4File::create(&part, header.clone(), names.clone())?;
        for f in list {
            file.add(&f.0, &f.1.read()?)?;
        }
        file.finish()?;
        std::fs::rename(&part, path)
    };
    save().inspect_err(|_| _ = std::fs::remove_file(&part))
}

struct Recording {
    path: PathBuf,
    since: i64,
    until: i64,
    /// Where its first and its last picture are in the stream.
    shows: Option<(i64, i64)>,
    file: Option<Mp4File>,
}

/// Beside the clip goes what its layers reacted to, if they are kept apart.
fn tape(path: &Path, screen: u32, from: i64, to: i64) {
    if let Err(e) = crate::studio::tape::save(path, screen, from, to) {
        crate::log(&format!("layers of {}: {e}", path.display()));
    }
}

/// `memory` keeps replays out of the disk, and `apart` means that pictures come as `Cmd::Picture`.
pub fn run(
    (name, screen): (String, u32),
    folder: PathBuf,
    memory: bool,
    apart: bool,
    input: mpsc::Receiver<Cmd>,
    kept: Arc<Kept>,
    event: impl Fn(Event) + Send + Clone + 'static,
) {
    let mut splitter = Splitter::new(apart);
    let mut ring: VecDeque<Piece> = VecDeque::new();
    let mut recording: Option<Recording> = None;
    let mut saves: Vec<(PathBuf, u32, i64)> = Vec::new();
    let mut threads: Vec<JoinHandle<()>> = Vec::new();
    let (mut keep, mut origin, mut count, mut ended) = (0i64, None, 0u64, false);
    while !ended {
        let list = match input.recv().unwrap_or(Cmd::End) {
            Cmd::Bytes(at, b) => splitter.feed(at, &b),
            Cmd::Picture(p) => splitter.picture(p),
            Cmd::Origin(t) => {
                origin = Some(t);
                vec![]
            }
            // The frame that starts the recording can have been on the screen for a moment already.
            Cmd::Record(path, t) => {
                let since = origin.map_or(i64::MIN, |o| t - o - SECOND * 6 / 10);
                recording = Some(Recording { path, since, until: i64::MAX, shows: None, file: None });
                vec![]
            }
            Cmd::StopRecord(t) => {
                if let (Some(r), Some(o)) = (&mut recording, origin) {
                    r.until = t - o;
                    splitter.cut_at(r.until);
                }
                vec![]
            }
            Cmd::Save(path, seconds, t) => {
                let at = t - origin.unwrap_or(t);
                splitter.cut_at(at);
                saves.push((path, seconds, at));
                vec![]
            }
            Cmd::Keep(seconds) => {
                keep = seconds as i64 * SECOND;
                vec![]
            }
            Cmd::End => {
                ended = true;
                splitter.finish()
            }
        };
        let Some(header) = splitter.header.clone() else { continue };
        for (f, data) in list {
            if let Some(r) = &mut recording {
                let add = |r: &mut Recording| -> std::io::Result<()> {
                    if r.file.is_none() && f.key && f.start >= r.since {
                        r.file = Some(Mp4File::create(&r.path, header.clone(), track_names())?);
                    }
                    if r.file.is_some() {
                        r.shows = Some((r.shows.map_or(f.start, |s| s.0), f.end));
                    }
                    r.file.as_mut().map_or(Ok(()), |file| file.add(&f, &data))
                };
                let done = add(r);
                if done.is_err() || f.end >= r.until {
                    let r = recording.take();
                    if let Some((path, (a, b), o)) = r.as_ref().and_then(|r| Some((r.path.clone(), r.shows?, origin?))) {
                        threads.push(std::thread::spawn(move || {
                            // For the pictures of a camera.
                            let _ = wasapi::initialize_mta().ok();
                            tape(&path, screen, o + a, o + b);
                        }));
                    }
                    if let Some(r) = &r {
                        let length = r.shows.map_or(0, |s| (s.1 - s.0) / SECOND);
                        crate::log(&format!("screen {screen}: recording ended after {length} s, {}", r.path.display()));
                    }
                    let file = r.and_then(|r| r.file);
                    if let Err(e) = done.and(file.map_or(Ok(()), Mp4File::finish)) {
                        event(Event::Trouble(say!("توقف التسجيل: {e}", "The recording stopped: {e}")));
                    }
                }
            }
            if keep == 0 {
                continue;
            }
            count += 1;
            let end = f.end;
            let data = if memory {
                Data::Memory(data)
            } else {
                let path = cache(&folder).join(format!("{name}-{count}.bin"));
                let done = std::fs::create_dir_all(cache(&folder)).and_then(|_| std::fs::write(&path, &data));
                if let Err(e) = done {
                    // Whatever is kept no longer joins up with what follows.
                    ring.clear();
                    keep = 0;
                    event(Event::Trouble(say!("توقف حفظ آخر الدقايق: {e}", "Replay stopped: {e}")));
                    continue;
                }
                Data::Disk(path)
            };
            ring.push_back(Arc::new((f, data)));
            ring.drain(..first(&ring, end - keep));
        }
        if keep == 0 {
            ring.clear();
        }
        let end = ring.back().map_or(0, |f| f.0.end);
        kept.time.store(ring.front().map_or(0, |f| end - f.0.start), Relaxed);
        kept.bytes.store(ring.iter().map(|f| f.0.bytes()).sum(), Relaxed);
        for (path, seconds, asked) in saves.extract_if(.., |s| ended || keep == 0 || s.2 <= end) {
            let from = end - seconds as i64 * SECOND;
            let list: Vec<Piece> = ring.iter().skip(first(&ring, from)).cloned().collect();
            let (header, names, event, origin) = (header.clone(), track_names(), event.clone(), origin.unwrap_or(0));
            let waited = (now() - origin - asked) / 10_000;
            // Copying gigabytes must not hold up the recording.
            threads.push(std::thread::spawn(move || {
                let begin = Instant::now();
                let done = if list.is_empty() {
                    Err(crate::lang::tr("ما فيه شي محفوظ للحين").to_string())
                } else {
                    write(&path, header, names, &list).map_err(|e| e.to_string())
                };
                if let (Ok(()), Some(a), Some(b)) = (&done, list.first(), list.last()) {
                    let wrote = begin.elapsed().as_millis();
                    let _ = wasapi::initialize_mta().ok();
                    tape(&path, screen, origin + a.0.start, origin + b.0.end);
                    crate::log(&format!(
                        "screen {screen}: saved {}, {} s and {} MB. The encoder took {waited} ms, writing {wrote} ms, layers {} ms",
                        path.display(),
                        (b.0.end - a.0.start) / SECOND,
                        list.iter().map(|f| f.0.bytes()).sum::<u64>() >> 20,
                        begin.elapsed().as_millis() - wrote
                    ));
                }
                event(Event::Saved(done.map(|_| path)));
            }));
        }
        threads.retain(|t| !t.is_finished());
    }
    if let Some((r, (a, b), o)) = recording.as_ref().and_then(|r| Some((r, r.shows?, origin?))) {
        tape(&r.path, screen, o + a, o + b);
    }
    if let Some(Err(e)) = recording.and_then(|r| r.file).map(Mp4File::finish) {
        event(Event::Trouble(say!("توقف التسجيل: {e}", "The recording stopped: {e}")));
    }
    kept.time.store(0, Relaxed);
    for t in threads {
        let _ = t.join();
    }
    // Stays if another screen still uses it.
    ring.clear();
    let _ = std::fs::remove_dir(cache(&folder));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_begin_with_a_key_frame() {
        let ring: VecDeque<Piece> = [(0, true), (20, false), (30, true), (50, false), (60, true)]
            .map(|(start, key)| Arc::new((Fragment::test(start, key), Data::Memory(vec![]))))
            .into();
        assert_eq!([0, 25, 30, 55, 99].map(|t| first(&ring, t)), [0, 0, 2, 2, 4]);
        assert_eq!(first(&ring, -5), 0); // less was kept than asked for
    }
}
