//! HEVC and AV1. Windows cannot write them into fragmented MP4, so what the encoder makes is
//! described here and joins the sound in `mp4::Splitter`.
use crate::config::Codec;
use crate::record::card::{Card, find};
use crate::record::mp4::{put, words};
use crate::record::store::Cmd;
use std::sync::Mutex;
use std::sync::mpsc::Sender;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::*;

/// The number of our video track; Windows counts its sound tracks from 1.
pub const TRACK: u32 = 1000;

/// One encoded picture.
pub struct Picture {
    /// Describes the video, with the first picture only.
    pub track: Option<Vec<u8>>,
    pub ticks: u32,
    pub key: bool,
    pub data: Vec<u8>,
}

/// What the graphics card of this name can encode, or any card without one. H.264 always works somehow.
pub fn available(card: &str) -> Vec<Codec> {
    static KNOWN: Mutex<Vec<(String, Vec<Codec>)>> = Mutex::new(vec![]);
    let mut known = KNOWN.lock().unwrap();
    if let Some(k) = known.iter().find(|k| k.0 == card) {
        return k.1.clone();
    }
    let on = find(card);
    let has = |c: &Codec| *c == Codec::H264 || unsafe { hardware(&c.format(), on.as_ref()) }.unwrap_or(false);
    let list: Vec<_> = [Codec::H264, Codec::Hevc, Codec::Av1].into_iter().filter(has).collect();
    known.push((card.into(), list.clone()));
    list
}

unsafe fn hardware(format: &GUID, on: Option<&Card>) -> Result<bool> {
    unsafe {
        let wanted = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: *format };
        let (mut list, mut n) = (std::ptr::null_mut(), 0);
        let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
        let mut only = None;
        if let Some(card) = on {
            MFCreateAttributes(&mut only, 1)?;
            let id = card.adapter.GetDesc1()?.AdapterLuid;
            let bytes = [id.LowPart.to_le_bytes(), id.HighPart.to_le_bytes()].concat();
            only.as_ref().unwrap().SetBlob(&MFT_ENUM_ADAPTER_LUID, &bytes)?;
        }
        MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(&wanted), only.as_ref(), &mut list, &mut n)?;
        for i in 0..n as usize {
            drop(std::ptr::read(list.add(i)));
        }
        CoTaskMemFree(Some(list as _));
        Ok(n > 0)
    }
}

impl Codec {
    pub fn format(self) -> GUID {
        match self {
            Codec::H264 => MFVideoFormat_H264,
            Codec::Hevc => MFVideoFormat_HEVC,
            Codec::Av1 => MFVideoFormat_AV1,
        }
    }
}

/// Receives what the encoder makes.
#[implement(IMFSampleGrabberSinkCallback2)]
pub struct Receiver {
    pub out: Sender<Cmd>,
    pub codec: Codec,
    pub size: (u32, u32),
    /// Ticks per second.
    pub scale: u32,
    /// The video has been described.
    pub told: Mutex<bool>,
}

impl IMFClockStateSink_Impl for Receiver_Impl {
    fn OnClockStart(&self, _: i64, _: i64) -> Result<()> {
        Ok(())
    }
    fn OnClockStop(&self, _: i64) -> Result<()> {
        Ok(())
    }
    fn OnClockPause(&self, _: i64) -> Result<()> {
        Ok(())
    }
    fn OnClockRestart(&self, _: i64) -> Result<()> {
        Ok(())
    }
    fn OnClockSetRate(&self, _: i64, _: f32) -> Result<()> {
        Ok(())
    }
}

impl IMFSampleGrabberSinkCallback_Impl for Receiver_Impl {
    fn OnSetPresentationClock(&self, _: Ref<IMFPresentationClock>) -> Result<()> {
        Ok(())
    }
    fn OnProcessSample(&self, _: *const GUID, _: u32, _: i64, length: i64, data: *const u8, size: u32) -> Result<()> {
        let bytes = unsafe { std::slice::from_raw_parts(data, size as usize) };
        let mut told = self.told.lock().unwrap();
        let (key, config, data) = match self.codec {
            Codec::Av1 => av1(bytes),
            _ => hevc(bytes),
        };
        let track = config.filter(|_| !*told).map(|c| track(self.codec, &c, self.size, self.scale));
        *told |= track.is_some();
        // Pictures before the first key frame could not be shown.
        if *told {
            let ticks = ((length * self.scale as i64 + 5_000_000) / 10_000_000) as u32;
            let _ = self.out.send(Cmd::Picture(Picture { track, ticks, key, data }));
        }
        Ok(())
    }
    fn OnShutdown(&self) -> Result<()> {
        Ok(())
    }
}

impl IMFSampleGrabberSinkCallback2_Impl for Receiver_Impl {
    fn OnProcessSampleEx(
        &self,
        major: *const GUID,
        flags: u32,
        time: i64,
        length: i64,
        data: *const u8,
        size: u32,
        _: Ref<IMFAttributes>,
    ) -> Result<()> {
        self.OnProcessSample(major, flags, time, length, data, size)
    }
}

/// The parts of a picture between their start codes.
fn units(b: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= b.len() {
        if b[i + 2] > 1 {
            i += 3;
        } else if b[i..i + 3] == [0, 0, 1] {
            starts.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends = starts.iter().skip(1).copied().chain([b.len()]);
    let cut = |(from, to): (usize, usize)| {
        let unit = &b[from + 3..to];
        // A unit never ends with zeros: they belong to the next start code.
        &unit[..unit.iter().rposition(|x| *x != 0).map_or(0, |i| i + 1)]
    };
    starts.iter().copied().zip(ends).map(cut).filter(|u| u.len() > 2).collect()
}

/// (is a key frame, description of the video if it came along, the picture as MP4 wants it).
fn hevc(b: &[u8]) -> (bool, Option<Vec<u8>>, Vec<u8>) {
    let (mut key, mut data) = (false, Vec::with_capacity(b.len() + 16));
    let mut sets: [Vec<&[u8]>; 3] = Default::default();
    for unit in units(b) {
        match unit[0] >> 1 & 63 {
            n @ 32..=34 => sets[n as usize - 32].push(unit),
            // Delimiters say nothing that MP4 does not.
            35 => {}
            n => {
                key |= (16..=21).contains(&n);
                words(&mut data, [unit.len() as u32]);
                data.extend(unit);
            }
        }
    }
    let config = sets[1].first().and_then(|sps| {
        // The description repeats 12 bytes of the sequence's own, without the bytes put in between
        // to avoid start codes.
        let mut plain: Vec<u8> = Vec::new();
        for (i, x) in sps.iter().take(24).enumerate() {
            if !(*x == 3 && i >= 2 && sps[i - 2..i] == [0, 0]) {
                plain.push(*x);
            }
        }
        let profile = plain.get(3..15)?;
        let mut c = vec![1];
        c.extend(profile);
        c.extend([0xf0, 0, 0xfc, 0xfd, 0xf8, 0xf8, 0, 0, (plain[2] >> 1 & 7) + 1 << 3 | (plain[2] & 1) << 2 | 3, 3]);
        for (i, list) in sets.iter().enumerate() {
            c.extend([0x80 | (32 + i as u8), 0, list.len() as u8]);
            for unit in list {
                c.extend((unit.len() as u16).to_be_bytes());
                c.extend(*unit);
            }
        }
        Some(c)
    });
    (key, config, data)
}

/// Reads single bits, first the highest.
struct Bits<'a>(&'a [u8], usize);

impl Bits<'_> {
    fn take(&mut self, n: usize) -> u32 {
        (0..n).fold(0, |v, _| {
            let bit = self.0.get(self.1 / 8).map_or(0, |b| b >> (7 - self.1 % 8) & 1);
            self.1 += 1;
            v << 1 | bit as u32
        })
    }
}

/// Like `hevc`.
fn av1(b: &[u8]) -> (bool, Option<Vec<u8>>, Vec<u8>) {
    let (mut data, mut config, mut at) = (Vec::with_capacity(b.len()), None, 0);
    while at < b.len() {
        let head = b[at];
        let mut from = at + 1 + (head >> 2 & 1) as usize;
        let mut size = 0;
        if head & 2 == 0 {
            size = b.len().saturating_sub(from);
        } else {
            for i in 0..8 {
                let x = b.get(from).copied().unwrap_or(0);
                from += 1;
                size |= (x as usize & 127) << (7 * i);
                if x < 128 {
                    break;
                }
            }
        }
        let end = (from + size).min(b.len());
        let whole = &b[at..end];
        match head >> 3 & 15 {
            // Delimiters do not belong into MP4.
            2 => {}
            kind => {
                if kind == 1 {
                    config = sequence(&b[from.min(end)..end]).map(|mut c| {
                        c.extend(whole);
                        c
                    });
                }
                data.extend(whole);
            }
        }
        at = end.max(at + 1);
    }
    // Encoders repeat the sequence header with every key frame, and only there.
    (config.is_some(), config, data)
}

/// The beginning of the description of an AV1 stream, from its sequence header.
fn sequence(b: &[u8]) -> Option<Vec<u8>> {
    let mut r = Bits(b, 0);
    let profile = r.take(3);
    r.take(1);
    if r.take(1) == 0 {
        let timing = r.take(1) == 1;
        if timing {
            r.take(32);
            r.take(32);
            if r.take(1) == 1 {
                // A number written with as many zeros in front as it has bits.
                let zeros = (0..32).take_while(|_| r.take(1) == 0).count();
                r.take(zeros);
            }
        }
        let model = timing && r.take(1) == 1;
        if model {
            r.take(5);
            r.take(32);
            r.take(10);
        }
        r.take(1);
        // Only the first way to play the stream matters, so the rest is not read.
        r.take(5 + 12);
    }
    let level = r.take(5);
    let tier = if level > 7 { r.take(1) } else { 0 };
    // 8 bits, 4:2:0, which is all we ever ask for.
    (b.len() > 2).then(|| vec![0x81, (profile << 5 | level) as u8, (tier << 7 | 0b0000_1100) as u8, 0])
}

/// The box that describes the video track.
fn track(codec: Codec, config: &[u8], (w, h): (u32, u32), scale: u32) -> Vec<u8> {
    let (entry, inner) = if codec == Codec::Av1 { (b"av01", b"av1C") } else { (b"hvc1", b"hvcC") };
    let matrix = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];
    let mut out = Vec::new();
    put(&mut out, b"trak", |o| {
        put(o, b"tkhd", |o| {
            words(o, [3, 0, 0, TRACK, 0, 0, 0, 0, 0, 0]);
            words(o, matrix);
            words(o, [w << 16, h << 16]);
        });
        put(o, b"mdia", |o| {
            put(o, b"mdhd", |o| words(o, [0, 0, 0, scale, 0, 0x55c4_0000]));
            put(o, b"hdlr", |o| {
                words(o, [0, 0]);
                o.extend(b"vide");
                words(o, [0, 0, 0]);
                o.extend(b"VideoHandler\0");
            });
            put(o, b"minf", |o| {
                put(o, b"vmhd", |o| words(o, [1, 0, 0]));
                put(o, b"dinf", |o| {
                    put(o, b"dref", |o| {
                        words(o, [0, 1]);
                        put(o, b"url ", |o| words(o, [1]));
                    })
                });
                put(o, b"stbl", |o| {
                    put(o, b"stsd", |o| {
                        words(o, [0, 1]);
                        put(o, entry, |o| {
                            words(o, [0, 1, 0, 0, 0, 0, w << 16 | h, 0x48_0000, 0x48_0000, 0, 0x1_0000]);
                            // The rest of an empty name of 32 bytes, and 24 bits per pixel.
                            o.extend([0; 30]);
                            words(o, [0x18_ffff]);
                            put(o, inner, |o| o.extend(config));
                            put(o, b"colr", |o| {
                                o.extend(b"nclx");
                                o.extend([0, 1, 0, 1, 0, 1, 0]);
                            });
                        });
                    });
                    for kind in [b"stts", b"stsc", b"stco"] {
                        put(o, kind, |o| words(o, [0, 0]));
                    }
                    put(o, b"stsz", |o| words(o, [0, 0, 0]));
                });
            });
        });
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hevc_pictures_become_mp4_samples() {
        let sps = [0x42, 1, 1, 1, 0x60, 0, 0, 3, 0, 0, 3, 0, 0, 3, 0, 0, 3, 0, 0x99, 0xa0];
        let mut stream = vec![0, 0, 0, 1, 0x40, 1, 7, 0, 0, 0, 1];
        stream.extend(sps);
        stream.extend([0, 0, 0, 1, 0x44, 1, 9, 0, 0, 1, 0x26, 1, 5, 0, 0, 1, 0x26, 1, 6]);
        let (key, config, data) = hevc(&stream);
        assert_eq!((key, data), (true, vec![0, 0, 0, 3, 0x26, 1, 5, 0, 0, 0, 3, 0x26, 1, 6]));
        let config = config.unwrap();
        // Profile and level, with the bytes that avoid start codes taken out.
        assert_eq!(config[..13], [1, 1, 0x60, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x99]);
        assert_eq!((config[21] & 3, config[22]), (3, 3));
        assert_eq!(hevc(&[0, 0, 1, 2, 1, 8]), (false, None, vec![0, 0, 0, 3, 2, 1, 8]));
    }

    #[test]
    fn av1_pictures_become_mp4_samples() {
        // A delimiter, a sequence header (as SVT-AV1 writes it for 1440p at 60 fps) and a frame.
        let sequence = [0x0a, 0x0c, 0, 0, 0, 0x62, 0xea, 0x7f, 0xec, 0xf8, 0x95, 0xf2, 0, 0x80];
        let stream = [&[0x12, 0][..], &sequence, &[0x32, 2, 1, 2]].concat();
        let (key, config, data) = av1(&stream);
        assert!(key && data == stream[2..]);
        assert_eq!(config.unwrap()[..4], [0x81, 12, 0x0c, 0]);
        assert_eq!(av1(&[0x12, 0, 0x32, 1, 7]), (false, None, vec![0x32, 1, 7]));
    }
}
