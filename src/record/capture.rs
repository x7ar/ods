//! One screen being captured, for its last minutes, a recording, or both at once.
use crate::config::{Codec, Config};
use crate::record::audio::now;
use crate::record::codec;
use crate::record::screens::Screen;
use crate::record::store::{self, Cmd, Event, Kept};
use crate::record::video;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

pub struct Capture {
    pub cfg: Config,
    pub started: i64,
    /// When the current recording began.
    pub recording: Option<i64>,
    /// The newest file it recorded to.
    pub file: PathBuf,
    pub kept: Arc<Kept>,
    stop: Arc<AtomicBool>,
    key: Arc<AtomicBool>,
    out: mpsc::Sender<Cmd>,
    thread: JoinHandle<Result<(), String>>,
}

impl Capture {
    /// `index` counts screens from 0. `ended` runs when the capture is over, for whatever reason.
    pub fn start(
        index: usize,
        screen: &Screen,
        cfg: &Config,
        event: impl Fn(Event) + Send + Clone + 'static,
        ended: impl FnOnce() + Send + 'static,
    ) -> Capture {
        let (out, input) = mpsc::channel();
        let (stop, key, kept) = (Arc::default(), Arc::default(), Arc::<Kept>::default());
        // The settings may come from a computer with another graphics card.
        let codec = if codec::available(&cfg.card).contains(&cfg.codec) { cfg.codec } else { Codec::H264 };
        let job = video::Job {
            codec,
            monitor: screen.monitor,
            screen: index as u32 + 1,
            rect: screen.rect,
            refresh: screen.refresh,
            fps: cfg.screen_fps(index),
            cfg: cfg.clone(),
            stop: Arc::clone(&stop),
            key: Arc::clone(&key),
            out: out.clone(),
            tape: Default::default(),
        };
        let thread = std::thread::spawn({
            let kept = kept.clone();
            move || {
                let (name, folder, memory) = (format!("{}-{}", index + 1, now()), job.cfg.folder.clone(), job.cfg.replay_ram);
                let store = std::thread::spawn(move || {
                    store::run((name, index as u32 + 1), folder, memory, codec != Codec::H264, input, kept, event)
                });
                let result = video::run(&job).map_err(|e| e.message());
                let _ = job.out.send(Cmd::End);
                let _ = store.join();
                ended();
                result
            }
        });
        Capture { cfg: cfg.clone(), started: now(), recording: None, file: PathBuf::new(), kept, stop, key, out, thread }
    }

    pub fn keep(&self, seconds: u32) {
        let _ = self.out.send(Cmd::Keep(seconds));
    }

    pub fn record(&mut self, path: PathBuf) {
        self.recording = Some(now());
        self.file = path.clone();
        let _ = self.out.send(Cmd::Record(path, now()));
        self.key.store(true, Relaxed);
    }

    /// Ends the recording and leaves the rest running.
    pub fn stop_record(&mut self) {
        self.recording = None;
        let _ = self.out.send(Cmd::StopRecord(now()));
        self.key.store(true, Relaxed);
    }

    pub fn save(&self, path: PathBuf, seconds: u32) {
        let _ = self.out.send(Cmd::Save(path, seconds, now()));
        // The frame shown now has to reach the encoder before it can be saved.
        self.key.store(true, Relaxed);
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }

    pub fn join(self) -> Result<(), String> {
        self.thread.join().unwrap_or_else(|_| Err(crate::lang::tr("خطأ داخلي").into()))
    }
}
