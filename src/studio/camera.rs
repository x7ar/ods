//! The camera's newest picture. All that show the same camera share one, and it turns off when the
//! last of them is gone.
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::*;

#[derive(Default)]
pub struct Picture {
    /// Counts the pictures; 0 means there is none yet.
    pub count: u64,
    pub w: u32,
    pub h: u32,
    /// BGRX, line after line from the top.
    pub pixels: Vec<u8>,
}

#[derive(Default)]
pub struct Feed {
    name: String,
    pub picture: Mutex<Picture>,
}

static FEEDS: Mutex<Vec<Weak<Feed>>> = Mutex::new(Vec::new());

/// Turns the camera with this name on, or the first one for an empty name.
pub fn open(name: &str) -> Arc<Feed> {
    let mut all = FEEDS.lock().unwrap();
    all.retain(|f| f.strong_count() > 0);
    if let Some(f) = all.iter().filter_map(Weak::upgrade).find(|f| f.name == name) {
        return f;
    }
    let feed = Arc::new(Feed { name: name.into(), ..Feed::default() });
    let weak = Arc::downgrade(&feed);
    all.push(weak.clone());
    std::thread::spawn(move || {
        let _ = wasapi::initialize_mta().ok();
        let mut trouble = String::new();
        while let Some(name) = weak.upgrade().map(|f| f.name.clone()) {
            // It may be unplugged, or in use by another program that is closed later.
            if let Err(e) = watch(&name, &weak)
                && e.message() != trouble
            {
                trouble = e.message();
                crate::log(&format!("camera: {trouble}"));
            }
            if let Some(f) = weak.upgrade() {
                *f.picture.lock().unwrap() = Picture::default();
            }
            for _ in 0..20 {
                if weak.strong_count() > 0 {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    });
    feed
}

fn devices() -> Result<Vec<(String, IMFActivate)>> {
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, 1)?;
        let a = a.unwrap();
        a.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
        let (mut list, mut n) = (std::ptr::null_mut(), 0);
        MFEnumDeviceSources(&a, &mut list, &mut n)?;
        let mut out = Vec::new();
        for i in 0..n as usize {
            let Some(d) = std::ptr::read(list.add(i)) else { continue };
            let (mut text, mut len) = (PWSTR::null(), 0);
            if d.GetAllocatedString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut text, &mut len).is_ok() {
                out.push((text.to_string().unwrap_or_default(), d));
                CoTaskMemFree(Some(text.0 as _));
            }
        }
        CoTaskMemFree(Some(list as _));
        Ok(out)
    }
}

pub fn names() -> Vec<String> {
    devices().unwrap_or_default().into_iter().map(|d| d.0).collect()
}

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// Reads pictures for as long as somebody wants them.
fn watch(name: &str, feed: &Weak<Feed>) -> Result<()> {
    let missing = || Error::new(MF_E_NOT_FOUND, "no camera");
    unsafe {
        let mut list = devices()?;
        let at = list.iter().position(|d| d.0 == name).or((name.is_empty() && !list.is_empty()).then_some(0)).ok_or_else(missing)?;
        let source: IMFMediaSource = list.swap_remove(at).1.ActivateObject()?;
        let mut a = None;
        MFCreateAttributes(&mut a, 1)?;
        let a = a.unwrap();
        a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromMediaSource(&source, &a)?;
        // 720p is plenty for a corner of the screen, and costs a fraction of what 4K does.
        let mut best: Option<(i64, IMFMediaType)> = None;
        for i in 0.. {
            let Ok(t) = reader.GetNativeMediaType(STREAM, i) else { break };
            let (size, rate) = (t.GetUINT64(&MF_MT_FRAME_SIZE)?, t.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(30 << 32 | 1));
            let fps = (rate >> 32) as i64 / (rate as u32).max(1) as i64;
            let score = ((size >> 32) as i64 - 1280).abs() + (size as u32 as i64 - 720).abs() + (24 - fps).max(0) * 100 + (fps - 30).max(0);
            if best.as_ref().is_none_or(|b| score < b.0) {
                best = Some((score, t));
            }
        }
        if let Some((_, t)) = best {
            reader.SetCurrentMediaType(STREAM, None, &t)?;
        }
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(STREAM, None, &t)?;
        let mut size = reader.GetCurrentMediaType(STREAM)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let done = loop {
            let (mut flags, mut sample) = (0, None);
            if let Err(e) = reader.ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample)) {
                break Err(e);
            }
            let Some(feed) = feed.upgrade() else { break Ok(()) };
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                size = reader.GetCurrentMediaType(STREAM)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break Err(missing());
            }
            let Some(sample) = sample else { continue };
            let (w, h) = ((size >> 32) as usize, size as u32 as usize);
            let buffer: IMF2DBuffer = match sample.GetBufferByIndex(0).and_then(|b| b.cast()) {
                Ok(b) => b,
                Err(e) => break Err(e),
            };
            let (mut first, mut pitch) = (std::ptr::null_mut(), 0);
            if let Err(e) = buffer.Lock2D(&mut first, &mut pitch) {
                break Err(e);
            }
            {
                let mut p = feed.picture.lock().unwrap();
                p.pixels.clear();
                for y in 0..h {
                    p.pixels.extend(std::slice::from_raw_parts(first.offset(y as isize * pitch as isize), w * 4));
                }
                (p.w, p.h, p.count) = (w as u32, h as u32, p.count + 1);
            }
            let _ = buffer.Unlock2D();
        };
        let _ = source.Shutdown();
        done
    }
}
