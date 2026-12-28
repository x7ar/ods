//! The song Spotify plays, as Windows knows it: no account and no internet needed. All that show it
//! share one watcher, which ends with the last of them.
use crate::ui::pictures::{Pixels, decode};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use windows::Media::Control::*;
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::Graphics::Imaging::GUID_WICPixelFormat32bppPBGRA;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::core::*;

#[derive(Clone)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// In seconds; the length is 0 while it is not known.
    pub at: f64,
    pub length: f64,
    seen: Instant,
    pub cover: Option<Arc<Pixels>>,
    /// The cover's main colour, red, green and blue from 0 to 1.
    pub tint: [f32; 3],
}

impl Song {
    /// Stands in for a song while there is none.
    pub fn none(title: String, artist: String) -> Song {
        Song { title, artist, playing: false, at: 64.0, length: 180.0, seen: Instant::now(), cover: None, tint: [0.2, 0.42, 0.36] }
    }

    pub fn new(title: &str, artist: &str, playing: bool, (at, length): (f64, f64), cover: Option<Arc<Pixels>>, tint: [f32; 3]) -> Song {
        Song { title: title.into(), artist: artist.into(), playing, at, length, seen: Instant::now(), cover, tint }
    }

    /// The same song after this many seconds, whatever the clock says.
    pub fn later(&self, seconds: f64) -> Song {
        Song { at: self.at() + if self.playing { seconds } else { 0.0 }, seen: Instant::now(), ..self.clone() }
    }

    /// How far it has played by now.
    pub fn at(&self) -> f64 {
        let gone = if self.playing { self.seen.elapsed().as_secs_f64() } else { 0.0 };
        (self.at + gone).clamp(0.0, self.length.max(0.0))
    }
}

#[derive(Default)]
pub struct Feed {
    pub song: Mutex<Option<Song>>,
}

pub fn open() -> Arc<Feed> {
    static FEED: Mutex<Weak<Feed>> = Mutex::new(Weak::new());
    let mut only = FEED.lock().unwrap();
    if let Some(f) = only.upgrade() {
        return f;
    }
    let feed = Arc::new(Feed::default());
    *only = Arc::downgrade(&feed);
    let weak = only.clone();
    std::thread::spawn(move || {
        let _ = wasapi::initialize_mta().ok();
        let mut trouble = String::new();
        while weak.strong_count() > 0 {
            if let Err(e) = watch(&weak)
                && e.message() != trouble
            {
                trouble = e.message();
                crate::log(&format!("music: {trouble}"));
            }
            if let Some(f) = weak.upgrade() {
                *f.song.lock().unwrap() = None;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    feed
}

fn watch(feed: &Weak<Feed>) -> Result<()> {
    let all = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.join()?;
    let mut cover: Option<(Vec<u8>, Arc<Pixels>, [f32; 3])> = None;
    let mut name = (String::new(), String::new());
    // A new song's cover comes a little after its name, so it is asked for a few more times.
    let mut asks = 0;
    while let Some(f) = feed.upgrade() {
        let song = spotify(&all).and_then(|s| {
            // While it starts or changes, some of this may be missing for a moment.
            let p = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
            let now = (p.Title().ok()?.to_string(), p.Artist().ok()?.to_string());
            if now.0.is_empty() {
                return None;
            }
            if now != name {
                (name, asks) = (now.clone(), 6);
            }
            if asks > 0 {
                asks -= 1;
                if let Some(bytes) = p.Thumbnail().ok().and_then(|t| read(&t).ok())
                    && cover.as_ref().is_none_or(|c| c.0 != bytes)
                {
                    cover = decode(&bytes, 640, &GUID_WICPixelFormat32bppPBGRA).ok().map(|p| {
                        let p = trim(p);
                        let tint = tint(&p);
                        (bytes, Arc::new(p), tint)
                    });
                }
            }
            let playing = s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).ok()?
                == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
            let (mut at, mut length) = (0.0, 0.0);
            if let Ok(t) = s.GetTimelineProperties() {
                length = t.EndTime().map_or(0.0, |t| t.Duration as f64 / 1e7);
                at = t.Position().map_or(0.0, |t| t.Duration as f64 / 1e7);
                let since = t.LastUpdatedTime().map_or(0, |t| t.UniversalTime);
                if playing && since > 0 {
                    let n = unsafe { GetSystemTimeAsFileTime() };
                    let n = (n.dwHighDateTime as i64) << 32 | n.dwLowDateTime as i64;
                    at += ((n - since) as f64 / 1e7).max(0.0);
                }
            }
            Some(Song {
                title: now.0,
                artist: now.1,
                playing,
                at,
                length,
                seen: Instant::now(),
                cover: cover.as_ref().map(|c| c.1.clone()),
                tint: cover.as_ref().map_or([0.16, 0.2, 0.24], |c| c.2),
            })
        });
        *f.song.lock().unwrap() = song;
        drop(f);
        std::thread::sleep(Duration::from_millis(500));
    }
    Ok(())
}

/// The desktop program and the one from the store name themselves differently.
fn spotify(all: &GlobalSystemMediaTransportControlsSessionManager) -> Option<GlobalSystemMediaTransportControlsSession> {
    let list = all.GetSessions().ok()?;
    list.into_iter().find(|s| s.SourceAppUserModelId().is_ok_and(|n| n.to_string().to_lowercase().contains("spotify")))
}

fn read(cover: &IRandomAccessStreamReference) -> Result<Vec<u8>> {
    let stream = cover.OpenReadAsync()?.join()?;
    let size = stream.Size()?.min(20_000_000) as u32;
    let from = DataReader::CreateDataReader(&stream)?;
    let mut out = vec![0; from.LoadAsync(size)?.join()? as usize];
    from.ReadBytes(&mut out)?;
    Ok(out)
}

/// Cuts off the empty edge around a cover, and the line below it, that Spotify adds for Windows.
fn trim((w, h, pixels): Pixels) -> Pixels {
    let (x, y, side) = (w * 34 / 300, h / 300, w * 233 / 300);
    let at = |x: u32, y: u32| ((y * w + x) * 4) as usize;
    let empty = |x: u32, y: u32| pixels[at(x, y) + 3] < 8;
    if w != h || w < 100 || ![(2, h / 2), (w - 3, h / 2), (2, 2), (w - 3, h - 3)].iter().all(|p| empty(p.0, p.1)) {
        return (w, h, pixels);
    }
    let rows = (y..y + side).flat_map(|r| pixels[at(x, r)..at(x + side, r)].iter().copied()).collect();
    (side, side, rows)
}

/// The colour most of a picture has, where strong colours count for more than grey ones.
fn tint((_, _, pixels): &Pixels) -> [f32; 3] {
    let (mut sum, mut all) = ([0f32; 3], 0f32);
    for p in pixels.as_chunks::<4>().0.iter().step_by(37) {
        let c = [p[2], p[1], p[0]].map(|v| v as f32 / 255.0);
        let (low, high) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        let weight = (high - low) * (high - low) + 0.004;
        (0..3).for_each(|i| sum[i] += c[i] * weight);
        all += weight;
    }
    sum.map(|v| v / all.max(1e-6))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_lose_their_edge() {
        let (w, h) = (300u32, 300u32);
        let mut p = vec![0u8; (w * h * 4) as usize];
        // The cover stands in the middle and is red; blue, green, red, how solid.
        for y in 1..235 {
            for x in 34..267 {
                p[((y * w + x) * 4) as usize..][..4].copy_from_slice(&[10, 20, 200, 255]);
            }
        }
        let cut = trim((w, h, p));
        assert_eq!((cut.0, cut.1), (233, 233));
        assert!(cut.2.chunks(4).all(|c| c == [10, 20, 200, 255]));
        let t = tint(&cut);
        assert!(t[0] > 0.7 && t[2] < 0.1);
        // One that fills its picture stays whole.
        assert_eq!(trim((200, 200, vec![255; 160_000])).0, 200);
    }
}
