//! Plays a recording in the editor: every sound track with its own volume, removed parts skipped,
//! and the picture following the sound. Windows decodes; the picture never leaves the graphics card.
use crate::editor::stretch::Stretch;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};
use wasapi::{AudioClient, AudioRenderClient, Direction, Handle, SampleType, StreamMode, WasapiError, WaveFormat};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::*;

const SECOND: f64 = 1e7;
const RATE: f64 = 48000.0;

/// A file and which of its sound tracks.
pub type Sound = (PathBuf, usize);

enum Cmd {
    Play,
    Pause,
    Seek(f64),
    Volumes(Vec<f32>),
    Sound(usize, Sound),
    /// The stretches that are played, in seconds.
    Parts(Vec<(f64, f64)>),
    Speed(f64),
    /// Begin again at the end.
    Repeat(bool),
}

#[derive(Default)]
struct State {
    time: f64,
    playing: bool,
    /// Grows with every jump, so the picture knows it has to follow.
    jumps: u64,
    quit: bool,
    frame: Option<ID3D11Texture2D>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn set(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap());
        self.changed.notify_all();
    }
}

pub struct Player {
    shared: Arc<Shared>,
    out: Option<mpsc::Sender<Cmd>>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Player {
    pub fn new(file: &Path, sounds: Vec<Sound>, device: &ID3D11Device, hwnd: HWND) -> Player {
        let shared = Arc::new(Shared { state: Mutex::default(), changed: Condvar::new() });
        let (out, input) = mpsc::channel();
        let hwnd = hwnd.0 as isize;
        let redraw = move || _ = unsafe { InvalidateRect(Some(HWND(hwnd as _)), None, false) };
        let sound = std::thread::spawn({
            let shared = shared.clone();
            move || {
                let _ = wasapi::initialize_mta().ok();
                listen(sounds, input, &shared, redraw);
                shared.set(|s| s.quit = true);
            }
        });
        let picture = std::thread::spawn({
            let (shared, device, file) = (shared.clone(), device.clone(), file.to_path_buf());
            move || {
                let _ = wasapi::initialize_mta().ok();
                if let Err(e) = Picture::open(&file, &device).and_then(|p| p.follow(&shared, redraw)) {
                    crate::log(&format!("preview {}: {e}", file.display()));
                    crate::ui::later(|u| u.toast("ما قدرت أعرض الفيديو في المعاينة."));
                }
            }
        });
        Player { shared, out: Some(out), threads: vec![sound, picture] }
    }

    fn send(&self, c: Cmd) {
        if let Some(out) = &self.out {
            let _ = out.send(c);
        }
    }

    pub fn play(&self) {
        self.shared.set(|s| s.playing = true);
        self.send(Cmd::Play);
    }
    pub fn pause(&self) {
        self.shared.set(|s| s.playing = false);
        self.send(Cmd::Pause);
    }
    pub fn seek(&self, to: f64) {
        self.shared.set(|s| {
            s.time = to;
            s.jumps += 1;
        });
        self.send(Cmd::Seek(to));
    }
    pub fn volumes(&self, list: Vec<f32>) {
        self.send(Cmd::Volumes(list));
    }
    pub fn sound(&self, track: usize, sound: Sound) {
        self.send(Cmd::Sound(track, sound));
    }
    pub fn parts(&self, list: Vec<(f64, f64)>) {
        self.send(Cmd::Parts(list));
    }
    /// 1 is as it was recorded.
    pub fn speed(&self, to: f64) {
        self.send(Cmd::Speed(to));
    }
    pub fn repeat(&self, on: bool) {
        self.send(Cmd::Repeat(on));
    }
    pub fn playing(&self) -> bool {
        self.shared.state.lock().unwrap().playing
    }
    pub fn time(&self) -> f64 {
        self.shared.state.lock().unwrap().time
    }
    pub fn frame(&self) -> Option<ID3D11Texture2D> {
        self.shared.state.lock().unwrap().frame.clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // The sound thread ends when nobody can send any more, and takes the picture with it.
        self.out = None;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

// ---- Sound ----

/// Decodes one sound track to stereo at 48 kHz.
pub struct Decoder {
    reader: IMFSourceReader,
    stream: u32,
    channels: usize,
    waiting: VecDeque<f32>,
    /// Frames before this one are not wanted after a jump.
    from: i64,
    ended: bool,
}

impl Decoder {
    pub fn open((file, track): &Sound) -> Result<Decoder> {
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file.as_path()), None)?;
            let all = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
            reader.SetStreamSelection(all, false)?;
            let is_sound = |i: &u32| reader.GetNativeMediaType(*i, 0).and_then(|t| t.GetMajorType()).is_ok_and(|t| t == MFMediaType_Audio);
            // Windows lists the tracks of a file from the last to the first. The video, which comes first
            // in recordings, shows whether it does.
            let mut sounds: Vec<u32> = (0..32).filter(is_sound).collect();
            if sounds.first() == Some(&0) {
                sounds.reverse();
            }
            let stream = *sounds.get(*track).ok_or(Error::from(MF_E_INVALIDSTREAMNUMBER))?;
            reader.SetStreamSelection(stream, true)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
            reader.SetCurrentMediaType(stream, None, &t)?;
            let channels = reader.GetCurrentMediaType(stream)?.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as usize;
            Ok(Decoder { reader, stream, channels, waiting: VecDeque::new(), from: 0, ended: false })
        }
    }

    fn seek(&mut self, to: f64) {
        self.waiting.clear();
        self.from = (to * RATE).round() as i64;
        let place = PROPVARIANT::from((to * SECOND) as i64);
        self.ended = unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &place) }.is_err();
    }

    /// The next piece, wherever the file ends one, as (first frame, stereo samples).
    pub fn next(&mut self) -> Option<(i64, Vec<f32>)> {
        unsafe {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            while sample.is_none() {
                self.reader.ReadSample(self.stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample)).ok()?;
                if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 {
                    return None;
                }
            }
            let buffer = sample?.ConvertToContiguousBuffer().ok()?;
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut p, None, Some(&mut n)).ok()?;
            let samples = std::slice::from_raw_parts(p as *const i16, n as usize / 2);
            let last = self.channels.min(2) - 1;
            let stereo = samples.chunks_exact(self.channels).flat_map(|f| [f[0], f[last]]).map(|s| s as f32 / 32768.0).collect();
            let _ = buffer.Unlock();
            Some(((time as f64 / SECOND * RATE).round() as i64, stereo))
        }
    }

    /// Adds the next frames to `out`.
    fn mix(&mut self, out: &mut [f32], volume: f32) {
        while self.waiting.len() < out.len() && !self.ended {
            let Some((at, samples)) = self.next() else {
                self.ended = true;
                break;
            };
            let end = self.from + self.waiting.len() as i64 / 2;
            // After a jump the first pieces begin too early.
            let skip = (end - at).clamp(0, samples.len() as i64 / 2) as usize;
            self.waiting.extend(&samples[skip * 2..]);
        }
        let n = self.waiting.len().min(out.len());
        self.waiting.drain(..n).zip(out.iter_mut()).for_each(|(s, o)| *o += s * volume);
        self.from += out.len() as i64 / 2;
    }
}

/// Where the sound goes. Without a working device time still has to pass.
enum Out {
    Device(AudioClient, AudioRenderClient, Handle),
    Nowhere(Instant, u64),
}

impl Out {
    fn open() -> Out {
        let open = || -> std::result::Result<Out, WasapiError> {
            let mut client = AudioClient::new_default_device_client(Direction::Render)?;
            let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None);
            client.initialize_client(
                &format,
                Direction::Render,
                StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 400_000 },
                None,
            )?;
            let event = client.set_get_eventhandle()?;
            let render = client.get_audiorenderclient()?;
            Ok(Out::Device(client, render, event))
        };
        open().unwrap_or_else(|e| {
            crate::log(&format!("preview sound: {e}"));
            Out::Nowhere(Instant::now(), 0)
        })
    }

    /// Frames there is room for, and frames written but not heard yet.
    fn room(&self) -> std::result::Result<(usize, usize), WasapiError> {
        Ok(match self {
            Out::Device(c, _, _) => (c.get_available_space_in_frames()? as usize, c.get_current_padding()? as usize),
            Out::Nowhere(start, written) => (((start.elapsed().as_secs_f64() * RATE) as u64).saturating_sub(*written) as usize, 0),
        })
    }

    fn write(&mut self, samples: &[f32]) -> std::result::Result<(), WasapiError> {
        match self {
            Out::Device(_, r, _) => {
                let bytes: Vec<u8> = samples.iter().flat_map(|s| s.clamp(-1.0, 1.0).to_le_bytes()).collect();
                r.write_to_device(&bytes, None)
            }
            Out::Nowhere(_, written) => {
                *written += samples.len() as u64 / 2;
                Ok(())
            }
        }
    }

    fn wait(&self) {
        match self {
            Out::Device(_, _, e) => _ = e.wait_for_event(50),
            Out::Nowhere(..) => std::thread::sleep(Duration::from_millis(10)),
        }
    }

    /// Starts from silence.
    fn restart(&mut self) {
        match self {
            Out::Device(c, _, _) => {
                let _ = c.stop_stream();
                let _ = c.reset_stream();
                let _ = c.start_stream();
            }
            Out::Nowhere(start, written) => (*start, *written) = (Instant::now(), 0),
        }
    }

    fn stop(&self) {
        if let Out::Device(c, _, _) = self {
            let _ = c.stop_stream();
        }
    }
}

fn listen(sounds: Vec<Sound>, input: mpsc::Receiver<Cmd>, shared: &Shared, redraw: impl Fn()) {
    let open = |s: &Sound| Decoder::open(s).inspect_err(|e| crate::log(&format!("preview sound {}: {e}", s.0.display()))).ok();
    let mut tracks: Vec<Option<Decoder>> = sounds.iter().map(open).collect();
    let mut volumes = vec![1.0f32; tracks.len()];
    let mut parts: Vec<(f64, f64)> = vec![];
    let mut out: Option<Out> = None;
    let (mut at, mut playing, mut repeat) = (0.0f64, false, false);
    // What is ready to be played, at the speed that is wanted.
    let (mut stretch, mut ready) = (Stretch::new(1.0), VecDeque::<f32>::new());
    let jump = |tracks: &mut Vec<Option<Decoder>>, to: f64| tracks.iter_mut().flatten().for_each(|t| t.seek(to));
    loop {
        // While paused there is nothing to do but wait for the next command.
        let mut next = if playing { input.try_recv().map_err(|e| e == mpsc::TryRecvError::Empty) } else { input.recv().map_err(|_| false) };
        let mut to = None;
        while let Ok(c) = next {
            match c {
                Cmd::Play => (playing, to) = (true, to.or(Some(at))),
                Cmd::Pause => {
                    playing = false;
                    at = shared.state.lock().unwrap().time;
                    out.iter().for_each(Out::stop);
                }
                // Only the last of many jumps matters.
                Cmd::Seek(t) => to = Some(t),
                Cmd::Volumes(v) => volumes = v,
                Cmd::Parts(p) => parts = p,
                Cmd::Repeat(on) => repeat = on,
                Cmd::Speed(s) => {
                    stretch.speed = s;
                    if playing {
                        to = to.or(Some(shared.state.lock().unwrap().time));
                    }
                }
                Cmd::Sound(i, s) => {
                    tracks[i] = open(&s);
                    tracks[i].iter_mut().for_each(|t| t.seek(at));
                }
            }
            next = input.try_recv().map_err(|e| e == mpsc::TryRecvError::Empty);
        }
        if next.is_err_and(|empty| !empty) {
            return;
        }
        if let Some(t) = to {
            at = t;
            stretch.clear();
            ready.clear();
            if playing {
                jump(&mut tracks, at);
                out.get_or_insert_with(Out::open).restart();
            }
        }
        let Some(device) = out.as_mut().filter(|_| playing) else { continue };
        let Ok((room, waiting)) = device.room() else {
            // Headphones were unplugged, for example.
            out = Some(Out::open());
            out.iter_mut().for_each(Out::restart);
            continue;
        };
        let room = room.min(RATE as usize / 20);
        let mut ended = false;
        while ready.len() < room * 2 {
            let mut part = parts.iter().copied().find(|p| at < p.1 - 0.5 / RATE);
            if part.is_none() && repeat {
                part = parts.first().copied().filter(|p| p.1 - p.0 > 0.1);
                at = part.map_or(at, |_| -1.0);
            }
            let Some((a, b)) = part else {
                ended = true;
                break;
            };
            if at < a {
                at = a;
                jump(&mut tracks, at);
            }
            let wanted = ((room - ready.len() / 2) as f64 * stretch.speed).ceil();
            let n = wanted.min(((b - at) * RATE).ceil()) as usize;
            let mut mixed = vec![0.0; n * 2];
            for (t, v) in tracks.iter_mut().zip(&volumes) {
                if let Some(t) = t {
                    t.mix(&mut mixed, *v);
                }
            }
            stretch.push(&mixed, &mut ready);
            at += n as f64 / RATE;
        }
        let n = ready.len().min(room * 2);
        if n > 0 {
            let _ = device.write(&ready.drain(..n).collect::<Vec<_>>());
        }
        if ended && ready.is_empty() {
            playing = false;
            let end = parts.last().map_or(at, |p| p.1);
            std::thread::sleep(Duration::from_secs_f64((waiting + n / 2) as f64 / RATE));
            shared.set(|s| (s.playing, s.time) = (false, end));
            device.stop();
            redraw();
        }
        if playing {
            let waiting = device.room().map_or(0, |r| r.1);
            let heard = at - (stretch.waiting() + (waiting + ready.len() / 2) as f64 * stretch.speed) / RATE;
            shared.set(|s| {
                // A jump that has just been asked for counts already.
                if s.playing {
                    s.time = heard.max(0.0);
                }
            });
            device.wait();
        }
    }
}

// ---- Picture ----

struct Frame {
    start: f64,
    end: f64,
    sample: IMFSample,
}

struct Picture {
    reader: IMFSourceReader,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// Shown in turn, so that the window never draws one that is being filled.
    ring: Vec<ID3D11Texture2D>,
    count: usize,
}

impl Picture {
    fn open(file: &Path, device: &ID3D11Device) -> Result<Picture> {
        unsafe {
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(device, token)?;
            let mut a = None;
            MFCreateAttributes(&mut a, 3)?;
            let a = a.unwrap();
            a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
            a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(file), &a)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_ARGB32)?;
            reader.SetCurrentMediaType(VIDEO, None, &t)?;
            Ok(Picture { reader, device: device.clone(), context: device.GetImmediateContext()?, ring: vec![], count: 0 })
        }
    }

    fn next(&self) -> Option<Frame> {
        unsafe {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            while sample.is_none() {
                self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample)).ok()?;
                if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 {
                    return None;
                }
            }
            let sample: IMFSample = sample?;
            let start = time as f64 / SECOND;
            Some(Frame { start, end: start + sample.GetSampleDuration().unwrap_or(0) as f64 / SECOND, sample })
        }
    }

    fn show(&mut self, f: &Frame) -> Result<ID3D11Texture2D> {
        unsafe {
            let buffer: IMFDXGIBuffer = f.sample.GetBufferByIndex(0)?.cast()?;
            let mut p = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut p)?;
            let from = ID3D11Texture2D::from_raw(p);
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            from.GetDesc(&mut desc);
            if self.ring.is_empty() {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: desc.Width,
                    Height: desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                };
                for _ in 0..3 {
                    let mut t = None;
                    self.device.CreateTexture2D(&desc, None, Some(&mut t))?;
                    self.ring.extend(t);
                }
            }
            self.count += 1;
            let to = &self.ring[self.count % self.ring.len()];
            self.context.CopySubresourceRegion(to, 0, 0, 0, 0, &from, buffer.GetSubresourceIndex()?, None);
            Ok(to.clone())
        }
    }

    /// Keeps showing the frame that belongs to the time of the sound.
    fn follow(mut self, shared: &Shared, redraw: impl Fn()) -> Result<()> {
        let mut now: Option<Frame> = None;
        let mut next = self.next();
        let mut seen = 0;
        loop {
            let (time, jumps) = {
                let mut s = shared.state.lock().unwrap();
                while !s.quit && !s.playing && s.jumps == seen && now.is_some() {
                    s = shared.changed.wait(s).unwrap();
                }
                if s.quit {
                    return Ok(());
                }
                (s.time, s.jumps)
            };
            let far = next.as_ref().is_some_and(|n| time > n.start + 1.0);
            // Short steps forward are quicker without going back to the last key frame.
            if now.as_ref().is_some_and(|n| time < n.start) || far && now.as_ref().is_none_or(|n| time >= n.end + 1.0) {
                let place = PROPVARIANT::from((time * SECOND) as i64);
                unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &place)? };
                now = None;
                next = self.next();
            }
            seen = jumps;
            let mut fresh = false;
            while next.as_ref().is_some_and(|n| n.start <= time + 0.001 || now.is_none()) {
                now = next.take();
                next = self.next();
                fresh = true;
            }
            if fresh && let Some(f) = &now {
                let texture = self.show(f)?;
                shared.state.lock().unwrap().frame = Some(texture);
                redraw();
            }
            let s = shared.state.lock().unwrap();
            if s.playing && !s.quit {
                let wait = next.as_ref().map_or(0.05, |n| n.start - time).clamp(0.002, 0.05);
                let _ = shared.changed.wait_timeout(s, Duration::from_secs_f64(wait)).unwrap();
            } else if now.is_none() && next.is_none() {
                // Nothing to show at all.
                let _ = shared.changed.wait_timeout(s, Duration::from_millis(100)).unwrap();
            }
        }
    }
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_come_in_the_order_of_the_file() {
        const N: usize = 48000;
        let file = std::env::temp_dir().join(format!("recorder-tracks-{}.mp4", std::process::id()));
        unsafe {
            let _ = wasapi::initialize_mta().ok();
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
            let sound = |kind: &GUID, bytes: u32| {
                let t = MFCreateMediaType().unwrap();
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
                t.SetGUID(&MF_MT_SUBTYPE, kind).unwrap();
                let block = if *kind == MFAudioFormat_PCM { 2 } else { 1 };
                for (key, value) in [
                    (&MF_MT_AUDIO_BITS_PER_SAMPLE, 16),
                    (&MF_MT_AUDIO_SAMPLES_PER_SECOND, N as u32),
                    (&MF_MT_AUDIO_NUM_CHANNELS, 1),
                    (&MF_MT_AUDIO_BLOCK_ALIGNMENT, block),
                    (&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes),
                ] {
                    t.SetUINT32(key, value).unwrap();
                }
                t
            };
            let sink = MFCreateSinkWriterFromURL(&HSTRING::from(file.as_path()), None, None).unwrap();
            for i in 0..3 {
                assert_eq!(sink.AddStream(&sound(&MFAudioFormat_AAC, 12_000)).unwrap(), i);
                sink.SetInputMediaType(i, &sound(&MFAudioFormat_PCM, N as u32 * 2), None).unwrap();
            }
            sink.BeginWriting().unwrap();
            // Every track is louder than the one before it.
            for i in 0..3 {
                let buffer = MFCreateMemoryBuffer(N as u32 * 2).unwrap();
                let mut p = std::ptr::null_mut();
                buffer.Lock(&mut p, None, None).unwrap();
                let samples = std::slice::from_raw_parts_mut(p as *mut i16, N);
                samples.iter_mut().enumerate().for_each(|(n, s)| *s = ((n as f32 * 0.06).sin() * 3000.0 * (i + 1) as f32) as i16);
                buffer.Unlock().unwrap();
                buffer.SetCurrentLength(N as u32 * 2).unwrap();
                let sample = MFCreateSample().unwrap();
                sample.AddBuffer(&buffer).unwrap();
                sample.SetSampleTime(0).unwrap();
                sample.SetSampleDuration(SECOND as i64).unwrap();
                sink.WriteSample(i, &sample).unwrap();
            }
            sink.Finalize().unwrap();
        }
        let loud = |track| {
            let mut d = Decoder::open(&(file.clone(), track)).unwrap();
            std::iter::from_fn(|| d.next()).flat_map(|p| p.1).fold(0f32, |a, s| a.max(s.abs()))
        };
        let loud = [loud(0), loud(1), loud(2)];
        let _ = std::fs::remove_file(&file);
        assert!(loud[0] * 1.5 < loud[1] && loud[1] * 1.2 < loud[2], "{loud:?}");
    }
}
