//! Takes the encoder's MP4 stream apart into fragments that start wherever we choose, and puts
//! fragments together into files. A file is playable while it grows, so a crash loses nothing, and
//! gets a full index at the end, so players and editors open it at once.
use crate::record::codec::{self, Picture};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

const SECOND: i64 = 10_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    size: u32,
    ticks: u32,
    key: bool,
}

/// What every file made from one stream starts with.
pub struct Header {
    moov: Vec<u8>,
    /// (track id, ticks per second); the video is first.
    tracks: Vec<(u32, u32)>,
}

/// A stretch of all tracks. Its data lies track after track, in the order of `runs`.
pub struct Fragment {
    /// In 100 ns since the stream began.
    pub start: i64,
    pub end: i64,
    /// Whether a file can begin here.
    pub key: bool,
    runs: Vec<Vec<Sample>>,
}

impl Fragment {
    pub fn bytes(&self) -> u64 {
        self.runs.iter().flatten().map(|s| s.size as u64).sum()
    }

    #[cfg(test)]
    pub fn test(start: i64, key: bool) -> Fragment {
        Fragment { start, end: start + 10, key, runs: vec![] }
    }
}

fn be32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |b| u32::from_be_bytes(b.try_into().unwrap()))
}

fn be64(b: &[u8], at: usize) -> u64 {
    (be32(b, at) as u64) << 32 | be32(b, at + 4) as u64
}

/// (type, length of the header, length of the whole box) of the box at the start of `b`.
fn head(b: &[u8]) -> Option<([u8; 4], usize, usize)> {
    let kind = b.get(4..8)?.try_into().ok()?;
    match be32(b, 0) {
        1 if b.len() >= 16 => Some((kind, 16, be64(b, 8) as usize)),
        1 => None,
        n => Some((kind, 8, n as usize)),
    }
}

/// The boxes inside a box: (type, whole box, contents).
fn children(mut b: &[u8]) -> Vec<([u8; 4], &[u8], &[u8])> {
    let mut list = Vec::new();
    while let Some((kind, h, n)) = head(b).filter(|(_, h, n)| n >= h && *n <= b.len()) {
        list.push((kind, &b[..n], &b[h..n]));
        b = &b[n..];
    }
    list
}

fn child<'a>(b: &'a [u8], path: &[&[u8; 4]]) -> &'a [u8] {
    path.iter().fold(b, |b, kind| children(b).into_iter().find(|c| c.0 == **kind).map_or(&[], |c| c.2))
}

pub fn put(out: &mut Vec<u8>, kind: &[u8; 4], fill: impl FnOnce(&mut Vec<u8>)) {
    let at = out.len();
    out.extend([0; 4]);
    out.extend(kind);
    fill(out);
    let n = (out.len() - at) as u32;
    out[at..at + 4].copy_from_slice(&n.to_be_bytes());
}

pub fn words(out: &mut Vec<u8>, list: impl IntoIterator<Item = u32>) {
    list.into_iter().for_each(|w| out.extend(w.to_be_bytes()));
}

fn time(ticks: u64, scale: u32) -> i64 {
    (ticks as i128 * SECOND as i128 / scale.max(1) as i128) as i64
}

impl Header {
    fn read(moov: &[u8]) -> Option<Header> {
        let inside = &moov[8..];
        let track = |t: &[u8]| {
            let (tkhd, mdhd) = (child(t, &[b"tkhd"]), child(t, &[b"mdia", b"mdhd"]));
            let long = |b: &[u8]| 8 * (b.first() == Some(&1)) as usize;
            (be32(tkhd, 12 + long(tkhd)), be32(mdhd, 12 + long(mdhd)))
        };
        let tracks: Vec<_> = children(inside).iter().filter(|c| &c.0 == b"trak").map(|c| track(c.2)).collect();
        (!tracks.is_empty() && tracks.iter().all(|t| t.1 > 0)).then(|| Header { moov: moov.to_vec(), tracks })
    }

    /// The header box with new lengths. With an index it describes a whole file, otherwise one that
    /// continues in fragments. `names` are those of the sound tracks.
    fn write(&self, index: Option<&[Track]>, names: &[String]) -> Vec<u8> {
        let set = |b: &[u8], short: usize, value: u64| {
            let mut b = b.to_vec();
            // Version 1 boxes have 8-byte times.
            if b[8] == 1 {
                b[short + 8..short + 16].copy_from_slice(&value.to_be_bytes());
            } else {
                b[short..short + 4].copy_from_slice(&(value.min(u32::MAX as u64) as u32).to_be_bytes());
            }
            b
        };
        let movie = {
            let b = child(&self.moov, &[b"moov", b"mvhd"]);
            be32(b, if b.first() == Some(&1) { 20 } else { 12 })
        };
        let length = |i: usize| index.map_or(0, |t| t[i].time);
        let in_movie = |i: usize| (length(i) as u128 * movie as u128 / self.tracks[i].1 as u128) as u64;
        let mut out = Vec::new();
        put(&mut out, b"moov", |out| {
            let mut n = 0;
            for (kind, whole, inside) in children(&self.moov[8..]) {
                match &kind {
                    b"mvhd" => out.extend(set(whole, 24, (0..self.tracks.len()).map(in_movie).max().unwrap_or(0))),
                    b"trak" => {
                        put(out, b"trak", |out| {
                            for (kind, whole, inside) in children(inside) {
                                match &kind {
                                    b"tkhd" => out.extend(set(whole, 28, in_movie(n))),
                                    b"mdia" => put(out, b"mdia", |out| {
                                        for (kind, whole, inside) in children(inside) {
                                            match &kind {
                                                b"mdhd" => out.extend(set(whole, 24, length(n))),
                                                b"hdlr" if n > 0 && n <= names.len() => put(out, b"hdlr", |out| {
                                                    out.extend(&inside[..inside.len().min(24)]);
                                                    out.extend(names[n - 1].bytes().chain([0]));
                                                }),
                                                b"minf" => put(out, b"minf", |out| {
                                                    for (kind, whole, inside) in children(inside) {
                                                        match index {
                                                            Some(t) if &kind == b"stbl" => t[n].write(out, inside),
                                                            _ => out.extend(whole),
                                                        }
                                                    }
                                                }),
                                                _ => out.extend(whole),
                                            }
                                        }
                                    }),
                                    _ => out.extend(whole),
                                }
                            }
                        });
                        n += 1;
                    }
                    b"mvex" if index.is_some() => {}
                    _ => out.extend(whole),
                }
            }
        });
        out
    }
}

struct Queue {
    samples: VecDeque<(Sample, Vec<u8>)>,
    /// In ticks: where the first waiting sample begins and where the last one ends.
    start: u64,
    end: u64,
}

/// Cuts the stream into fragments at every key frame, and wherever `cut_at` asks.
#[derive(Default)]
pub struct Splitter {
    buf: Vec<u8>,
    /// Position in the stream of the first byte of `buf`.
    at: u64,
    /// (track, position of the data in the stream, samples), waiting for their data.
    runs: Vec<(usize, u64, Vec<Sample>)>,
    pub header: Option<Arc<Header>>,
    queues: Vec<Queue>,
    /// In video ticks.
    cuts: VecDeque<u64>,
    wanted: Vec<i64>,
    apart: bool,
    /// The box that describes those pictures.
    video: Option<Vec<u8>>,
    /// Pictures from before the stream's header.
    early: Vec<Picture>,
}

/// The header with one more track in front of the others.
fn with_video(moov: &[u8], video: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    put(&mut out, b"moov", |out| {
        let mut video = Some(video);
        for (kind, whole, inside) in children(&moov[8..]) {
            if &kind == b"trak" || &kind == b"mvex" {
                out.extend(video.take().unwrap_or_default());
            }
            if &kind == b"mvex" {
                put(out, b"mvex", |out| {
                    out.extend(inside);
                    put(out, b"trex", |out| words(out, [0, codec::TRACK, 1, 0, 0, 0]));
                });
            } else {
                out.extend(whole);
            }
        }
    });
    out
}

impl Splitter {
    /// `apart` means that the pictures do not come with the stream but through `picture`.
    pub fn new(apart: bool) -> Splitter {
        Splitter { apart, ..Default::default() }
    }

    /// Ends a fragment with the video frame shown at `time`, so everything until then becomes usable.
    pub fn cut_at(&mut self, time: i64) {
        self.wanted.push(time);
    }

    pub fn feed(&mut self, position: u64, bytes: &[u8]) -> Vec<(Fragment, Vec<u8>)> {
        // At the end the encoder goes back to fill in lengths, which we write ourselves.
        if position == self.at + self.buf.len() as u64 {
            self.buf.extend(bytes);
        }
        self.read()
    }

    /// One picture of a stream that came without any.
    pub fn picture(&mut self, p: Picture) -> Vec<(Fragment, Vec<u8>)> {
        let first = p.track.is_some();
        self.video = self.video.take().or(p.track.clone());
        self.early.push(p);
        if first { self.read() } else { self.ready(false) }
    }

    fn read(&mut self) -> Vec<(Fragment, Vec<u8>)> {
        if self.apart && self.video.is_none() {
            return vec![];
        }
        let mut used = 0;
        while let Some((kind, h, n)) = head(&self.buf[used..]).filter(|(_, h, n)| n >= h && used + n <= self.buf.len()) {
            let whole = self.buf[used..used + n].to_vec();
            let data_at = self.at + (used + h) as u64;
            used += n;
            match &kind {
                b"moov" if self.header.is_none() => {
                    let whole = self.video.as_ref().map_or(whole.clone(), |v| with_video(&whole, v));
                    if let Some(h) = Header::read(&whole) {
                        self.queues = h.tracks.iter().map(|_| Queue { samples: VecDeque::new(), start: 0, end: 0 }).collect();
                        self.header = Some(Arc::new(h));
                    }
                }
                b"moof" => self.runs = self.read_runs(&whole[h..]),
                b"mdat" => {
                    for (track, at, samples) in std::mem::take(&mut self.runs) {
                        let mut from = h + at.saturating_sub(data_at) as usize;
                        for s in samples {
                            let data = whole.get(from..from + s.size as usize).unwrap_or_default().to_vec();
                            from += s.size as usize;
                            self.push(track, s, data);
                        }
                    }
                }
                _ => {}
            }
        }
        self.buf.drain(..used);
        self.at += used as u64;
        self.ready(false)
    }

    fn read_runs(&self, moof: &[u8]) -> Vec<(usize, u64, Vec<Sample>)> {
        let mut runs = Vec::new();
        for (_, _, traf) in children(moof).into_iter().filter(|c| &c.0 == b"traf") {
            let tfhd = child(traf, &[b"tfhd"]);
            let Some(track) = self.header.as_ref().and_then(|h| h.tracks.iter().position(|t| t.0 == be32(tfhd, 4))) else { continue };
            let base = if be32(tfhd, 0) & 1 != 0 { be64(tfhd, 8) } else { 0 };
            for (_, _, trun) in children(traf).into_iter().filter(|c| &c.0 == b"trun") {
                let flags = be32(trun, 0) & 0xff_ffff;
                let mut at = 8;
                let mut next = |bit: u32| {
                    if flags & bit == 0 {
                        return 0;
                    }
                    at += 4;
                    be32(trun, at - 4)
                };
                let from = base + next(1) as u64;
                next(4);
                let samples = (0..be32(trun, 4)).map(|_| {
                    let (ticks, size, how) = (next(0x100), next(0x200), next(0x400));
                    next(0x800);
                    Sample { size, ticks, key: how & 0x1_0000 == 0 }
                });
                runs.push((track, from, samples.collect()));
            }
        }
        runs
    }

    fn push(&mut self, track: usize, sample: Sample, data: Vec<u8>) {
        let q = &mut self.queues[track];
        if track == 0 && sample.key && q.end > 0 && self.cuts.back() != Some(&q.end) {
            self.cuts.push_back(q.end);
        }
        q.end += sample.ticks as u64;
        q.samples.push_back((sample, data));
        if track == 0 {
            let (end, scale) = (q.end, self.header.as_ref().map_or(1, |h| h.tracks[0].1));
            let before = self.wanted.len();
            self.wanted.retain(|w| time(end, scale) < *w);
            if self.wanted.len() < before {
                self.cuts.push_back(end);
            }
        }
    }

    /// Fragments that all tracks have reached the end of.
    fn ready(&mut self, all: bool) -> Vec<(Fragment, Vec<u8>)> {
        let Some(header) = self.header.clone() else { return vec![] };
        for p in std::mem::take(&mut self.early) {
            self.push(0, Sample { size: p.data.len() as u32, ticks: p.ticks, key: p.key }, p.data);
        }
        let scale = |i: usize| header.tracks[i].1;
        let mut list = Vec::new();
        while let Some(&cut) = self.cuts.front() {
            let end = time(cut, scale(0));
            if !all && self.queues.iter().enumerate().any(|(i, q)| time(q.end, scale(i)) < end) {
                break;
            }
            self.cuts.pop_front();
            let last = all && self.cuts.is_empty();
            let start = time(self.queues[0].start, scale(0));
            let key = self.queues[0].samples.front().is_some_and(|s| s.0.key);
            let mut data = Vec::new();
            let mut runs = Vec::new();
            for (i, q) in self.queues.iter_mut().enumerate() {
                let mut run = Vec::new();
                // A sound sample goes where most of it is heard.
                while let Some((s, d)) = q.samples.pop_front_if(|s| last || time(q.start + s.0.ticks as u64 / 2, scale(i)) < end) {
                    q.start += s.ticks as u64;
                    data.extend(d);
                    run.push(s);
                }
                runs.push(run);
            }
            if !runs[0].is_empty() {
                list.push((Fragment { start, end, key, runs }, data));
            }
        }
        list
    }

    /// Everything that is left, when the stream has ended.
    pub fn finish(&mut self) -> Vec<(Fragment, Vec<u8>)> {
        if let Some(q) = self.queues.first() {
            self.cuts.push_back(q.end);
        }
        self.ready(true)
    }
}

/// The index of one track.
#[derive(Default)]
struct Track {
    /// Length so far, in ticks.
    time: u64,
    sizes: Vec<u32>,
    /// (samples, ticks of each).
    times: Vec<(u32, u32)>,
    keys: Vec<u32>,
    /// (position in the file, samples).
    chunks: Vec<(u64, u32)>,
}

impl Track {
    fn write(&self, out: &mut Vec<u8>, old: &[u8]) {
        let table = |out: &mut Vec<u8>, kind, list: Vec<u32>, per: usize| {
            put(out, kind, |out| {
                words(out, [0, (list.len() / per) as u32]);
                words(out, list);
            })
        };
        put(out, b"stbl", |out| {
            out.extend(children(old).into_iter().filter(|c| &c.0 == b"stsd").flat_map(|c| c.1));
            table(out, b"stts", self.times.iter().flat_map(|t| [t.0, t.1]).collect(), 2);
            if self.keys.len() < self.sizes.len() {
                table(out, b"stss", self.keys.clone(), 1);
            }
            let mut per_chunk = Vec::new();
            for (i, c) in self.chunks.iter().enumerate() {
                if i == 0 || self.chunks[i - 1].1 != c.1 {
                    per_chunk.extend([i as u32 + 1, c.1, 1]);
                }
            }
            table(out, b"stsc", per_chunk, 3);
            put(out, b"stsz", |out| {
                words(out, [0, 0, self.sizes.len() as u32]);
                words(out, self.sizes.iter().copied());
            });
            table(out, b"co64", self.chunks.iter().flat_map(|c| [(c.0 >> 32) as u32, c.0 as u32]).collect(), 2);
        });
    }
}

pub struct Mp4File {
    file: File,
    header: Arc<Header>,
    names: Vec<String>,
    position: u64,
    count: u32,
    tracks: Vec<Track>,
}

const TYPE: &[u8] = b"\0\0\0\x20ftypisom\0\0\x02\0isomiso6avc1mp41";

impl Mp4File {
    pub fn create(path: &Path, header: Arc<Header>, names: Vec<String>) -> io::Result<Mp4File> {
        let mut start = TYPE.to_vec();
        // Turned into the start of the one big data box when the file is finished.
        put(&mut start, b"free", |out| words(out, [0, 0]));
        start.extend(header.write(None, &names));
        let mut file = File::create_new(path)?;
        file.write_all(&start)?;
        let tracks = header.tracks.iter().map(|_| Track::default()).collect();
        Ok(Mp4File { file, header, names, position: start.len() as u64, count: 0, tracks })
    }

    pub fn add(&mut self, f: &Fragment, data: &[u8]) -> io::Result<()> {
        self.count += 1;
        let mut out = Vec::new();
        let mut offsets = Vec::new();
        put(&mut out, b"moof", |out| {
            put(out, b"mfhd", |out| words(out, [0, self.count]));
            for ((t, run), (id, _)) in self.tracks.iter().zip(&f.runs).zip(&self.header.tracks).filter(|r| !r.0.1.is_empty()) {
                put(out, b"traf", |out| {
                    put(out, b"tfhd", |out| words(out, [0x2_0000, *id]));
                    put(out, b"tfdt", |out| words(out, [0x100_0000, (t.time >> 32) as u32, t.time as u32]));
                    put(out, b"trun", |out| {
                        words(out, [0x701, run.len() as u32]);
                        offsets.push((out.len(), run.iter().map(|s| s.size).sum::<u32>()));
                        words(out, [0]);
                        words(out, run.iter().flat_map(|s| [s.ticks, s.size, if s.key { 0x200_0000 } else { 0x101_0000 }]));
                    });
                });
            }
        });
        let mut from = out.len() as u32 + 8;
        for (at, size) in offsets {
            out[at..at + 4].copy_from_slice(&from.to_be_bytes());
            from += size;
        }
        words(&mut out, [data.len() as u32 + 8]);
        out.extend(b"mdat");
        self.file.write_all(&out)?;
        self.file.write_all(data)?;
        let mut at = self.position + out.len() as u64;
        self.position = at + data.len() as u64;
        for (t, run) in self.tracks.iter_mut().zip(&f.runs).filter(|r| !r.1.is_empty()) {
            t.chunks.push((at, run.len() as u32));
            for s in run {
                at += s.size as u64;
                t.time += s.ticks as u64;
                t.sizes.push(s.size);
                if s.key {
                    t.keys.push(t.sizes.len() as u32);
                }
                match t.times.last_mut() {
                    Some(l) if l.1 == s.ticks => l.0 += 1,
                    _ => t.times.push((1, s.ticks)),
                }
            }
        }
        Ok(())
    }

    /// Adds the full index, then hides the fragments' own boxes inside one data box.
    pub fn finish(mut self) -> io::Result<()> {
        self.file.write_all(&self.header.write(Some(&self.tracks), &self.names))?;
        self.file.sync_data()?;
        let at = TYPE.len() as u64;
        let mut big = Vec::new();
        words(&mut big, [1]);
        big.extend(b"mdat");
        big.extend((self.position - at).to_be_bytes());
        self.file.seek(SeekFrom::Start(at))?;
        self.file.write_all(&big)
    }
}

/// What a file contains.
#[derive(Debug, Default, PartialEq)]
pub struct Info {
    pub seconds: f64,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    /// The names of the sound tracks. Files from elsewhere call them all the same, or nothing.
    pub sounds: Vec<String>,
}

pub fn info(path: &Path) -> Option<Info> {
    let mut f = File::open(path).ok()?;
    let mut files = Splitter::default();
    let (mut info, mut scale, mut ticks) = (Info::default(), 0, 0);
    loop {
        let mut start = Vec::new();
        (&mut f).take(16).read_to_end(&mut start).ok()?;
        let Some((kind, h, n)) = head(&start).filter(|(_, h, n)| n >= h) else { break };
        if &kind != b"moov" && &kind != b"moof" {
            f.seek(SeekFrom::Current(n as i64 - start.len() as i64)).ok()?;
            continue;
        }
        (&mut f).take((n as u64).checked_sub(16)?).read_to_end(&mut start).ok()?;
        if &kind == b"moof" {
            // Only a file that was never finished still consists of fragments.
            ticks += files.read_runs(&start[h..]).iter().filter(|r| r.0 == 0).flat_map(|r| &r.2).map(|s| s.ticks as u64).sum::<u64>();
            continue;
        }
        let header = Header::read(&start)?;
        let tracks = children(&start[h..]).into_iter().filter(|c| &c.0 == b"trak").map(|c| c.2);
        let is = |t: &[u8], kind| child(t, &[b"mdia", b"hdlr"]).get(8..12) == Some(kind);
        let video = tracks.clone().find(|t| is(t, b"vide"))?;
        let name = |t| {
            let text = child(t, &[b"mdia", b"hdlr"]).get(24..).unwrap_or_default();
            String::from_utf8_lossy(text.split(|b| *b == 0).next().unwrap_or_default()).into_owned()
        };
        info.sounds = tracks.filter(|t| is(t, b"soun")).map(name).collect();
        let size = child(video, &[b"tkhd"]);
        (info.width, info.height) = (be32(size, size.len().checked_sub(8)?) >> 16, be32(size, size.len() - 4) >> 16);
        scale = header.tracks[0].1;
        let movie = child(&start[h..], &[b"mvhd"]);
        let (rate, length) =
            if movie.first() == Some(&1) { (be32(movie, 20), be64(movie, 24)) } else { (be32(movie, 12), be32(movie, 16) as u64) };
        info.seconds = length as f64 / rate.max(1) as f64;
        // Our own clock runs a thousand times per frame. Elsewhere, ask how long most frames last.
        let times = child(video, &[b"mdia", b"minf", b"stbl", b"stts"]);
        let common = times.get(8..).unwrap_or_default().chunks_exact(8).max_by_key(|t| be32(t, 0)).map_or(0, |t| be32(t, 4));
        info.fps = if scale % 1000 == 0 { scale / 1000 } else { (scale + common / 2) / common.max(1) };
        files.header = Some(Arc::new(header));
    }
    if info.seconds == 0.0 && scale > 0 {
        info.seconds = ticks as f64 / scale as f64;
    }
    if !(10..=240).contains(&info.fps) {
        info.fps = 60;
    }
    (info.seconds > 0.0).then_some(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream as Windows writes it: one video track (1000 ticks/s) and one sound track (48000).
    fn stream(video: &[(u32, bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        put(&mut out, b"moov", |out| {
            put(out, b"mvhd", |out| words(out, [0, 0, 0, 1000, 0]));
            for (id, scale) in [(1, 1000), (2, 48000)] {
                put(out, b"trak", |out| {
                    put(out, b"tkhd", |out| words(out, [0, 0, 0, id, 0, 0]));
                    put(out, b"mdia", |out| {
                        put(out, b"mdhd", |out| words(out, [0, 0, 0, scale, 0]));
                        put(out, b"hdlr", |out| {
                            words(out, [0, 0]);
                            out.extend(if id == 1 { b"vide" } else { b"soun" });
                            words(out, [0, 0, 0]);
                            out.extend(b"Handler\0");
                        });
                    });
                });
            }
            put(out, b"mvex", |_| {});
        });
        for (i, (ticks, key)) in video.iter().enumerate() {
            let start = out.len();
            let sound = ticks * 48;
            let moof = |out: &mut Vec<u8>, base: u32| {
                put(out, b"moof", |out| {
                    for (id, off, t, size, how) in [(1, 0, *ticks, 3, if *key { 0 } else { 0x1_0000 }), (2, 3, sound, 2, 0)] {
                        put(out, b"traf", |out| {
                            put(out, b"tfhd", |out| words(out, [1, id, 0, base]));
                            put(out, b"trun", |out| words(out, [0x100_0f01, 1, off, t, size, how, 0]));
                        });
                    }
                })
            };
            let mut one = Vec::new();
            moof(&mut one, 0);
            moof(&mut out, (start + one.len() + 8) as u32);
            put(&mut out, b"mdat", |out| out.extend([i as u8, 0xaa, 0xbb, i as u8, 0xcc]));
        }
        out
    }

    fn split(video: &[(u32, bool)], cut: Option<i64>) -> (Splitter, Vec<(Fragment, Vec<u8>)>) {
        let mut s = Splitter::default();
        let (mut list, mut at) = (Vec::new(), 0);
        cut.into_iter().for_each(|c| s.cut_at(c));
        // In odd pieces, because boxes do not arrive whole.
        for piece in stream(video).chunks(7) {
            list.extend(s.feed(at, piece));
            at += piece.len() as u64;
        }
        assert!(s.feed(0, b"late header change").is_empty());
        list.extend(s.finish());
        (s, list)
    }

    #[test]
    fn cuts_at_key_frames_and_on_request() {
        let video = [(100, true), (100, false), (100, true), (100, false), (100, false)];
        let shape = |l: &[(Fragment, Vec<u8>)]| l.iter().map(|f| (f.0.start, f.0.end, f.0.key, f.0.runs[1].len())).collect::<Vec<_>>();
        let (_, list) = split(&video, None);
        assert_eq!(shape(&list), [(0, 2_000_000, true, 2), (2_000_000, 5_000_000, true, 3)]);
        assert_eq!(list[1].1, [2, 0xaa, 0xbb, 3, 0xaa, 0xbb, 4, 0xaa, 0xbb, 2, 0xcc, 3, 0xcc, 4, 0xcc]);
        // Asking for 0.35 s gives everything up to the end of the frame shown then.
        let (_, list) = split(&video, Some(3_500_000));
        assert_eq!(shape(&list)[1..], [(2_000_000, 4_000_000, true, 2), (4_000_000, 5_000_000, false, 1)]);
    }

    #[test]
    fn writes_a_file_that_points_at_its_data() {
        let (s, list) = split(&[(100, true), (100, false), (100, true)], None);
        let path = std::env::temp_dir().join(format!("recorder-test-{}.mp4", std::process::id()));
        let mut f = Mp4File::create(&path, s.header.clone().unwrap(), vec!["موسيقى".into()]).unwrap();
        for (frag, data) in &list {
            f.add(frag, data).unwrap();
        }
        // Before the end it is a normal fragmented file.
        let growing = std::fs::read(&path).unwrap();
        assert_eq!(
            children(&growing).iter().map(|c| c.0).collect::<Vec<_>>(),
            [*b"ftyp", *b"free", *b"moov", *b"moof", *b"mdat", *b"moof", *b"mdat"]
        );
        f.finish().unwrap();
        let whole = std::fs::read(&path).unwrap();
        assert_eq!(info(&path).unwrap().sounds, ["موسيقى"]);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(children(&whole).iter().map(|c| c.0).collect::<Vec<_>>(), [*b"ftyp", *b"mdat", *b"moov"]);
        assert_eq!(be32(child(&whole, &[b"moov", b"mvhd"]), 16), 300);
        assert!(child(&whole, &[b"moov", b"mvex"]).is_empty());
        assert_eq!(growing.len(), whole.len() - children(&whole)[2].1.len());
    }
}
