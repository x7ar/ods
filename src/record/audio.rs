//! Captures every group of programs and the microphone as separate, time-aligned 48 kHz stereo tracks.
//!
//! Each program is recorded at its source. Recording "everything the computer plays" instead would
//! go wrong on computers with a sound mixer, which plays all programs, and often the microphone, a
//! second time.
use crate::config::{Config, MicMode, Route};
use crate::lang::tr;
use crate::record::sessions::{Processes, Sessions, choose, parent};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::time::Duration;
use wasapi::{
    AudioCaptureClient, AudioClient, Device, DeviceEnumerator, Direction, Handle, SampleType, StreamMode, WasapiError, WaveFormat,
    initialize_mta,
};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Performance::*;

pub const RATE: i64 = 48000;
/// How long a track may lag before it is filled with silence.
const LATENCY: i64 = RATE / 10;
/// How many frames the encoder gets at once. AAC works in blocks of 1024.
const BATCH: i64 = 4096;
/// How long to sleep between two looks at what Windows has recorded. With 40 ms the times that Windows
/// gives for the pieces are so far off that the sound jumps to and fro.
const PAUSE: Duration = Duration::from_millis(20);
/// Clock differences smaller than this are ignored, so audio stays continuous.
const TOLERANCE: i64 = RATE * 30 / 1000;
/// How often to look for programs and microphones that came or went, in 100 ns. Windows announces
/// programs that begin to play, so this only has to notice the rest.
const FOLLOW: i64 = 40_000_000;

/// One block of audio: the first track is the mix, then each group, then the microphone.
pub struct Block {
    pub start: i64,
    pub tracks: Vec<Vec<i16>>,
}

/// Windows' high-resolution clock in 100 ns units, shared by audio and video.
pub fn now() -> i64 {
    let (mut c, mut f) = (0, 0);
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    (c as i128 * 10_000_000 / f as i128) as i64
}

/// How loud the recorded microphone was in its last packet, and when that came.
static VOICE: AtomicU32 = AtomicU32::new(0);
static HEARD: AtomicI64 = AtomicI64::new(0);

/// The microphone's peak from 0 to 1, or nothing if no capture is listening to it.
pub fn voice() -> Option<f32> {
    // Muted microphones may send nothing at all for a while.
    let age = now() - HEARD.load(Relaxed);
    (age < 20_000_000).then(|| if age < 1_500_000 { f32::from_bits(VOICE.load(Relaxed)) } else { 0.0 })
}

/// Which program belongs to which group. It may change while a capture runs.
static ROUTE: RwLock<Option<Route>> = RwLock::new(None);
/// Counts the changes.
static CHANGES: AtomicU32 = AtomicU32::new(0);

/// The microphone's own volume in percent.
static MIC: AtomicU32 = AtomicU32::new(100);

pub fn set_route(route: &Route, mic: u32) {
    MIC.store(mic, Relaxed);
    *ROUTE.write().unwrap() = Some(route.clone());
    CHANGES.fetch_add(1, Relaxed);
}

fn route() -> Route {
    ROUTE.read().unwrap().clone().unwrap_or_default()
}

/// How loud the user wants each of these tracks, the last of which is the microphone.
fn volumes(count: usize) -> Vec<f32> {
    let mut list: Vec<u32> = route().groups.iter().map(|g| g.volume).collect();
    list.resize(count - 1, 100);
    list.into_iter().chain([MIC.load(Relaxed)]).map(|v| v as f32 / 100.0).collect()
}

/// What the tracks of a file are called.
pub fn track_names() -> Vec<String> {
    let groups = route().groups.into_iter().map(|g| tr(&g.name).to_string());
    std::iter::once(tr("الكل").to_string()).chain(groups).chain([tr("المايك").to_string()]).collect()
}

/// Something Windows records sound from.
struct Source {
    client: AudioClient,
    capture: AudioCaptureClient,
    _event: Handle,
}

#[derive(Clone, Debug, PartialEq)]
enum From {
    /// The microphone with this id.
    Mic(String),
    /// This process and those it started.
    App(u32),
}

/// The sound of one program or microphone on its way into a track.
struct Stream {
    from: From,
    track: usize,
    source: Option<Source>,
    /// Interleaved stereo that has not been sent yet.
    buf: VecDeque<f32>,
    /// The next packet starts a new stretch of sound, so place it exactly.
    resync: bool,
    /// Why it could not be opened, so that repeated attempts are logged once.
    trouble: String,
    /// Nothing more will come; what is left is still sent.
    over: bool,
}

/// Where a packet goes on a track that ends at `end`: (silent frames to insert, packet frames to drop).
fn place(end: i64, pos: i64, frames: i64, tolerance: i64) -> (i64, i64) {
    if pos > end + tolerance {
        (pos - end, 0)
    } else if pos < end - tolerance {
        (0, (end - pos).min(frames))
    } else {
        (0, 0)
    }
}

impl Source {
    fn new(mut client: AudioClient) -> Result<Source, WasapiError> {
        let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None);
        let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 5_000_000 };
        client.initialize_client(&format, Direction::Capture, mode, None)?;
        let event = client.set_get_eventhandle()?;
        let capture = client.get_audiocaptureclient()?;
        client.start_stream()?;
        Ok(Source { client, capture, _event: event })
    }
}

impl Stream {
    fn new(from: From, track: usize) -> Stream {
        Stream { from, track, source: None, buf: VecDeque::new(), resync: true, trouble: String::new(), over: false }
    }

    fn open(&mut self, name: &str, client: Result<AudioClient, WasapiError>) {
        self.resync = true;
        match client.and_then(Source::new) {
            Ok(s) => {
                crate::log(&format!("sound of {name} goes to track {}", self.track + 1));
                (self.source, self.trouble) = (Some(s), String::new());
            }
            Err(e) if e.to_string() != self.trouble => {
                self.trouble = e.to_string();
                crate::log(&format!("sound of {name} unavailable: {e}"));
            }
            Err(_) => {}
        }
    }

    fn close(&mut self) {
        if let Some(s) = self.source.take() {
            let _ = s.client.stop_stream();
        }
    }

    /// Takes over everything Windows has buffered. `sent` is the frame index where `buf` begins.
    fn read(&mut self, t0: i64, sent: i64) -> Result<(), WasapiError> {
        let Some(source) = &self.source else { return Ok(()) };
        let mut raw = VecDeque::new();
        while source.capture.get_next_packet_size()?.unwrap_or(0) > 0 {
            raw.clear();
            let info = source.capture.read_from_device_to_deque(&mut raw)?;
            let frames = raw.len() as i64 / 8;
            let now = now();
            let mut time = info.timestamp as i64;
            if (now - time).abs() > 10_000_000 {
                time = now - frames * 10_000_000 / RATE;
            }
            let pos = (time - t0) * RATE / 10_000_000;
            let end = sent + self.buf.len() as i64 / 2;
            let (pad, skip) = place(end, pos, frames, if self.resync { 0 } else { TOLERANCE });
            self.resync = skip == frames;
            self.buf.extend(std::iter::repeat_n(0.0, pad as usize * 2));
            let bytes = raw.make_contiguous();
            let samples = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b));
            if matches!(self.from, From::Mic(_)) {
                VOICE.store(samples.clone().fold(0.0, |m: f32, v| m.max(v.abs())).to_bits(), Relaxed);
                HEARD.store(now, Relaxed);
            }
            self.buf.extend(samples.skip(skip as usize * 2));
        }
        Ok(())
    }
}

/// Puts the microphone in both ears. Many microphones only fill one of the two channels.
#[derive(Default)]
struct Shaper {
    /// How loud each channel was lately.
    level: [f32; 2],
    /// How much of each channel is used.
    gain: Option<[f32; 2]>,
}

impl Shaper {
    fn apply(&mut self, mode: MicMode, block: &mut [f32]) {
        let pairs = block.as_chunks_mut::<2>().0;
        let fade = 0.5f32.powf(pairs.len() as f32 / RATE as f32);
        for (c, level) in self.level.iter_mut().enumerate() {
            let power = pairs.iter().map(|p| p[c] * p[c]).sum::<f32>() / pairs.len().max(1) as f32;
            *level = power.max(*level * fade);
        }
        let [l, r] = self.level;
        let from = self.gain.unwrap_or([0.5, 0.5]);
        let to = match mode {
            MicMode::Stereo => return,
            MicMode::Left => [1.0, 0.0],
            MicMode::Right => [0.0, 1.0],
            MicMode::Mono if l == 0.0 && r == 0.0 => from,
            // Mixing in a channel 30 dB quieter would only make the voice half as loud.
            MicMode::Mono if l > r * 1000.0 => [1.0, 0.0],
            MicMode::Mono if r > l * 1000.0 => [0.0, 1.0],
            MicMode::Mono => [0.5, 0.5],
        };
        // Changes are spread over the block, so they do not click.
        let from = self.gain.replace(to).unwrap_or(to);
        let n = pairs.len() as f32;
        for (i, p) in pairs.iter_mut().enumerate() {
            let at = |c: usize| from[c] + (to[c] - from[c]) * i as f32 / n;
            *p = [p[0] * at(0) + p[1] * at(1); 2];
        }
    }
}

/// Changes how loud a block is. The change is spread over it, so it does not click.
fn amplify(block: &mut [f32], from: f32, to: f32) {
    if (from, to) == (1.0, 1.0) {
        return;
    }
    let n = block.len() as f32 / 2.0;
    for (i, p) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let gain = from + (to - from) * i as f32 / n;
        *p = p.map(|v| v * gain);
    }
}

/// Several loud programs together exceed what a file can hold. Bending the peaks sounds far better
/// than cutting them off.
fn soften(v: f32) -> f32 {
    const KNEE: f32 = 0.8;
    if v.abs() <= KNEE { v } else { v.signum() * (KNEE + (1.0 - KNEE) * ((v.abs() - KNEE) / (1.0 - KNEE)).tanh()) }
}

pub fn processes() -> Processes {
    let mut list = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return list };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            list.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..len])));
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    list
}

/// The names of all microphones.
pub fn microphones() -> Vec<String> {
    let list = || -> Result<Vec<String>, WasapiError> {
        let all = DeviceEnumerator::new()?.get_device_collection(Direction::Capture)?;
        (0..all.get_nbr_devices()?).map(|i| all.get_device_at_index(i)?.get_friendlyname()).collect()
    };
    list().unwrap_or_default()
}

/// The microphone with this name, or the default one while it is missing.
pub fn microphone(name: &str) -> Result<Device, WasapiError> {
    let all = DeviceEnumerator::new()?;
    let named = || all.get_device_collection(Direction::Capture)?.get_device_with_name(name);
    if name.is_empty() {
        all.get_default_device(Direction::Capture)
    } else {
        named().or_else(|_| all.get_default_device(Direction::Capture))
    }
}

/// Opens what is missing and ends what is gone or has moved: programs come and go long after the
/// capture began, and so do microphones. Failures are tried again next time.
fn follow(streams: &mut Vec<Stream>, sessions: Option<&mut Sessions>, cfg: &Config) {
    let (all, route) = (processes(), route());
    let name = |pid: u32| all.iter().find(|p| p.0 == pid).map(|p| p.2.as_str());
    let own = std::process::id();
    let playing = sessions.map(Sessions::list).unwrap_or_default();
    let last = cfg.route.groups.len();
    // The number of tracks stays what it was when the capture began.
    let group = |pid| name(pid).filter(|_| pid != own).and_then(|n| route.group(n)).map(|g| g.min(last - 1));
    let apps: Vec<_> = playing.iter().map(|(pid, _)| (*pid, group(*pid))).collect();
    let mut wanted: Vec<_> = choose(&apps, |pid| parent(&all, pid)).into_iter().map(|(pid, g)| (From::App(pid), g)).collect();
    let mic = if cfg.mic { microphone(&cfg.mic_device).ok() } else { None };
    if let Some(id) = mic.as_ref().and_then(|m| m.get_id().ok()) {
        wanted.push((From::Mic(id), last));
    }
    for s in streams.iter_mut().filter(|s| !s.over && !wanted.iter().any(|w| w.0 == s.from && w.1 == s.track)) {
        s.over = true;
        s.close();
    }
    for (from, track) in wanted {
        let at = streams.iter().position(|s| !s.over && s.from == from && s.track == track).unwrap_or_else(|| {
            streams.push(Stream::new(from, track));
            streams.len() - 1
        });
        let s = &mut streams[at];
        if s.source.is_some() {
            continue;
        }
        match (&s.from, &mic) {
            (From::App(pid), _) => {
                let pid = *pid;
                s.open(name(pid).unwrap_or("?"), AudioClient::new_application_loopback_client(pid, true));
            }
            (_, Some(mic)) => s.open("the microphone", mic.get_iaudioclient()),
            _ => {}
        }
    }
}

/// One capture that gets the sound. Several captures share what is recorded, because recording every
/// program once for each screen was half of the processor time that all of this took.
struct Guest {
    stop: Arc<AtomicBool>,
    /// Asked for the number of tracks, once they can be recorded.
    ready: Option<mpsc::Sender<usize>>,
    t0: mpsc::Receiver<i64>,
    out: mpsc::Sender<Block>,
    /// Frames on the common clock: where its file begins, what comes next, and where it ends.
    start: Option<i64>,
    next: i64,
    end: Option<i64>,
}

impl Guest {
    /// Hands over its part of these tracks, which begin at `from`. False when it needs no more.
    fn take(&mut self, from: i64, tracks: &[Vec<i16>]) -> bool {
        let Some(start) = self.start else { return true };
        let to = (from + tracks[0].len() as i64 / 2).min(self.end.unwrap_or(i64::MAX));
        if to > self.next {
            // Sound from before it was known where the file begins is gone, but its place is not.
            let silence = (from.min(to) - self.next).max(0) as usize * 2;
            let last = (to - from).max(0) as usize * 2;
            let first = ((self.next - from).max(0) as usize * 2).min(last);
            let part = |t: &Vec<i16>| [&vec![0; silence], &t[first..last]].concat();
            if self.out.send(Block { start: self.next - start, tracks: tracks.iter().map(part).collect() }).is_err() {
                return false;
            }
            self.next = to;
        }
        self.end.is_none_or(|e| self.next < e)
    }
}

/// What captures must agree on to share their sound: the microphone, how it is recorded, and the number of groups.
type Kind = (bool, String, MicMode, usize);

/// Everything that is recording sound now, and those who get it.
static SHARED: Mutex<Vec<(Kind, Vec<Guest>)>> = Mutex::new(vec![]);

/// Reports how many tracks there will be (mix included) once every source is open, waits for the
/// recording's start time, then sends aligned blocks until `stop`.
pub fn join(cfg: &Config, stop: Arc<AtomicBool>, ready: mpsc::Sender<usize>, t0: mpsc::Receiver<i64>, out: mpsc::Sender<Block>) {
    let guest = Guest { stop, ready: Some(ready), t0, out, start: None, next: 0, end: None };
    let kind = (cfg.mic, cfg.mic_device.clone(), cfg.mic_mode, cfg.route.groups.len());
    let mut shared = SHARED.lock().unwrap();
    if let Some(s) = shared.iter_mut().find(|s| s.0 == kind) {
        return s.1.push(guest);
    }
    shared.push((kind.clone(), vec![guest]));
    let cfg = cfg.clone();
    std::thread::spawn(move || {
        if std::panic::catch_unwind(|| run(&cfg, &kind)).is_err() {
            // Nobody may wait for sound that will never come: the pictures go on without it.
            SHARED.lock().unwrap_or_else(|e| e.into_inner()).retain(|s| s.0 != kind);
            SHARED.clear_poison();
        }
    });
}

/// Records for all guests of this kind until the last one has left.
fn run(cfg: &Config, kind: &Kind) {
    let _ = initialize_mta().ok();
    // Every group has its track even while it is silent, so all files of one setting look alike.
    let count = cfg.route.groups.len() + 1;
    let ring = Arc::new(AtomicBool::new(false));
    let mut sessions = Sessions::new(Some(ring.clone())).inspect_err(|e| crate::log(&format!("sounds: {e}"))).ok();
    let mut streams = Vec::new();
    let mut seen = CHANGES.load(Relaxed);
    follow(&mut streams, sessions.as_mut(), cfg);
    let mut checked = now();
    let t0 = checked;
    let frame = |time: i64| (time - t0) * RATE / 10_000_000;

    let mut shaper = Shaper::default();
    let mut gains = volumes(count);
    let mut sent = 0;
    loop {
        let mut leaving = false;
        {
            let mut shared = SHARED.lock().unwrap();
            let at = shared.iter().position(|s| s.0 == *kind).unwrap();
            let guests = &mut shared[at].1;
            guests.retain_mut(|g| {
                if let Some(ready) = g.ready.take() {
                    let _ = ready.send(count + 1);
                }
                if g.start.is_none() {
                    match g.t0.try_recv() {
                        Ok(t) => (g.start, g.next) = (Some(frame(t)), frame(t)),
                        // It ended before its first picture.
                        Err(e) => return e == mpsc::TryRecvError::Empty,
                    }
                }
                if g.end.is_none() && g.stop.load(Relaxed) {
                    g.end = Some(frame(now()).max(g.next));
                }
                leaving |= g.end.is_some();
                true
            });
            if guests.is_empty() {
                shared.remove(at);
                break;
            }
        }
        std::thread::sleep(PAUSE);
        let changes = CHANGES.load(Relaxed);
        if ring.swap(false, Relaxed) || changes != seen || now() - checked > FOLLOW {
            seen = changes;
            follow(&mut streams, sessions.as_mut(), cfg);
            checked = now();
        }
        let due = frame(now()) - LATENCY;
        for s in streams.iter_mut().filter(|s| !s.over) {
            if let Err(e) = s.read(t0, sent) {
                crate::log(&format!("sound for track {} stopped: {e}", s.track + 1));
                s.close();
            }
            let missing = due - (sent + s.buf.len() as i64 / 2);
            if missing > 0 {
                s.buf.extend(std::iter::repeat_n(0.0, missing as usize * 2));
                s.resync = true;
            }
        }
        // Every write wakes the encoder of each track, so fewer and larger ones cost much less. Whoever
        // is leaving does not have to wait for that.
        let frames = due - sent;
        if frames <= 0 || frames < BATCH && !leaving {
            continue;
        }
        let n = frames as usize * 2;
        let mut sums = vec![vec![0f32; n]; count];
        for s in &mut streams {
            let have = n.min(s.buf.len());
            sums[s.track].iter_mut().zip(s.buf.drain(..have)).for_each(|(sum, v)| *sum += v);
        }
        streams.retain(|s| !s.over || !s.buf.is_empty());
        shaper.apply(cfg.mic_mode, &mut sums[count - 1]);
        let new = volumes(count);
        sums.iter_mut().zip(gains.iter().zip(&new)).for_each(|(sum, (from, to))| amplify(sum, *from, *to));
        gains = new;
        let mut mix = vec![0f32; n];
        for track in &sums {
            mix.iter_mut().zip(track).for_each(|(m, v)| *m += v);
        }
        let pcm = |list: Vec<f32>| list.into_iter().map(|v| (soften(v) * 32767.0) as i16).collect();
        let tracks: Vec<Vec<i16>> = std::iter::once(mix).chain(sums).map(pcm).collect();
        if let Some(s) = SHARED.lock().unwrap().iter_mut().find(|s| s.0 == *kind) {
            s.1.retain_mut(|g| g.take(sent, &tracks));
        }
        sent = due;
    }
    streams.iter_mut().for_each(Stream::close);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placing_packets() {
        assert_eq!(place(1000, 1010, 480, 1440), (0, 0)); // jitter: keep continuous
        assert_eq!(place(1000, 5000, 480, 1440), (4000, 0)); // gap: insert silence
        assert_eq!(place(5000, 1000, 480, 1440), (0, 480)); // far behind: drop
        assert_eq!(place(0, -200, 480, 0), (0, 200)); // recorded before the start: trim
        assert_eq!(place(0, 200, 480, 0), (200, 0)); // resync is exact
    }

    #[test]
    fn everybody_gets_his_part_of_the_sound() {
        let (out, input) = mpsc::channel();
        let guest = |start| Guest {
            stop: Default::default(),
            ready: None,
            t0: mpsc::channel().1,
            out: out.clone(),
            start,
            next: start.unwrap_or(0),
            end: None,
        };
        // Two tracks where every sample tells its place.
        let tracks = |from: i64, n: i64| vec![(from..from + n).flat_map(|i| [i as i16; 2]).collect::<Vec<_>>(); 2];
        let got =
            || -> Vec<(i64, Vec<i16>)> { input.try_iter().map(|b| (b.start, b.tracks[1].iter().step_by(2).copied().collect())).collect() };
        assert!(guest(None).take(0, &tracks(0, 10)) && got().is_empty());
        let mut g = guest(Some(14));
        assert!(g.take(0, &tracks(0, 10)) && got().is_empty());
        assert!(g.take(10, &tracks(10, 8)) && g.take(18, &tracks(18, 2)));
        assert_eq!(got(), [(0, vec![14, 15, 16, 17]), (4, vec![18, 19])]);
        // It ends in the middle of a piece, at once or later.
        g.end = Some(23);
        assert!(!g.take(20, &tracks(20, 10)));
        assert_eq!(got(), [(6, vec![20, 21, 22])]);
        // One that came too late has silence where it missed something, and never a gap.
        let mut g = guest(Some(5));
        g.end = Some(100);
        assert!(g.take(8, &tracks(8, 3)));
        assert_eq!(got(), [(0, vec![0, 0, 0, 8, 9, 10])]);
        let mut g = guest(Some(5));
        g.end = Some(7);
        assert!(!g.take(8, &tracks(8, 3)));
        assert_eq!(got(), [(0, vec![0, 0])]);
    }

    #[test]
    fn microphone_modes() {
        let run = |mode, input: [f32; 2]| {
            let (mut s, mut b) = (Shaper::default(), [input; 480].concat());
            s.apply(mode, &mut b);
            [b[0], b[1], b[958], b[959]]
        };
        assert_eq!(run(MicMode::Stereo, [0.4, 0.2]), [0.4, 0.2, 0.4, 0.2]);
        assert_eq!(run(MicMode::Left, [0.4, 0.2]), [0.4; 4]);
        assert_eq!(run(MicMode::Right, [0.4, 0.2]), [0.2; 4]);
        assert_eq!(run(MicMode::Mono, [0.5, 0.25]), [0.375; 4]);
        // One empty channel: full strength in both ears.
        assert_eq!(run(MicMode::Mono, [0.4, 0.0]), [0.4; 4]);
        assert_eq!(run(MicMode::Mono, [0.0, 0.4]), [0.4; 4]);
        assert_eq!(run(MicMode::Mono, [0.0, 0.0]), [0.0; 4]);
    }

    #[test]
    fn volumes_change_without_a_click() {
        let run = |from, to| {
            let mut b = vec![0.1f32; 200];
            amplify(&mut b, from, to);
            b
        };
        // Nothing the user did not ask for is changed.
        assert_eq!(run(1.0, 1.0), vec![0.1; 200]);
        assert_eq!(run(0.5, 0.5), vec![0.05; 200]);
        let b = run(1.0, 3.0);
        assert!(b[0] == 0.1 && b[199] > 0.29 && b.windows(3).all(|w| w[2] - w[0] < 0.0021));
    }

    #[test]
    fn loud_mixes_stay_in_range() {
        assert_eq!([0.5, -0.8, 0.0].map(soften), [0.5, -0.8, 0.0]);
        assert!(soften(3.0) <= 1.0 && soften(-9.0) >= -1.0);
        assert!(soften(1.0) > soften(0.9) && soften(0.9) > 0.8);
    }
}
