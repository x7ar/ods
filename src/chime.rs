//! The short sounds that say what the program just did: its own, or files of the user's.
use crate::beside_program;
use crate::editor::export;
use crate::lang::tr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use windows::Win32::Media::Audio::*;
use windows::core::PCWSTR;

/// Notes in Hz, played one after the other, and how each of them sounds.
struct Sound {
    notes: &'static [f32],
    /// From one note to the next, and how long the last one rings, in seconds.
    gap: f32,
    ring: f32,
    /// What a note is made of: (times its pitch, how strong, how fast it fades).
    tones: &'static [(f32, f32, f32)],
    /// The most that can come together.
    most: f32,
}

const fn soft(notes: &'static [f32]) -> Sound {
    Sound { notes, gap: 0.11, ring: 0.45, tones: &[(1.0, 1.0, 9.0), (2.0, 0.15, 9.0)], most: 1.6 }
}

/// Small bells going up, like an achievement on a console. Our own notes, not a recording of one.
const BELLS: Sound = Sound {
    notes: &[659.3, 987.8, 1318.5, 1661.2],
    gap: 0.075,
    ring: 1.5,
    tones: &[(1.0, 1.0, 3.6), (2.0, 0.35, 5.0), (2.76, 0.16, 8.0), (5.4, 0.05, 16.0)],
    most: 3.4,
};

#[derive(Clone, Copy, PartialEq)]
pub enum When {
    Saved,
    Start,
    Stop,
    Error,
}

/// The program's own sounds, as the settings call them. Any other name is a file in `folder`.
pub const TROPHY: &str = "trophy";
pub const SOFT: &str = "soft";
/// Longer sounds would talk into the game, so files are cut after this many seconds.
const LONGEST: &str = "10";

const RATE: usize = 48000;

/// How loud the loudest moment is, up to 1. Even at full volume it stays far below what a file can hold.
fn peak(volume: u32) -> f32 {
    0.3 * (volume as f32 / 100.0).powi(2)
}

/// Rounded, fading notes.
fn samples(sound: &Sound, volume: u32) -> Vec<i16> {
    let peak = peak(volume);
    let seconds = 0.03 + sound.notes.len() as f32 * sound.gap + sound.ring;
    let count = (seconds * RATE as f32) as usize;
    let at = |i: usize| {
        let time = i as f32 / RATE as f32;
        let note = |(n, hz): (usize, &f32)| {
            // Waking the speakers up swallows the first moment.
            let t = time - 0.03 - n as f32 * sound.gap;
            if t < 0.0 {
                return 0.0;
            }
            let turn = std::f32::consts::TAU * hz * t;
            let tones = sound.tones.iter().map(|(times, strong, fades)| strong * (-fades * t).exp() * (times * turn).sin());
            (t / 0.012).min(1.0) * tones.sum::<f32>()
        };
        let sum: f32 = sound.notes.iter().enumerate().map(note).sum();
        let end = ((seconds - time) / 0.05).clamp(0.0, 1.0);
        ((sum / sound.most).clamp(-1.0, 1.0) * end * peak * 32767.0) as i16
    };
    (0..count).map(at).collect()
}

fn wav(samples: &[i16], channels: u16) -> Vec<u8> {
    let bytes = samples.len() as u32 * 2;
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1u16, channels].map(u16::to_le_bytes).concat()); // 1 is PCM
    out.extend([RATE as u32, RATE as u32 * 2 * channels as u32].map(u32::to_le_bytes).concat());
    out.extend([2 * channels, 16].map(u16::to_le_bytes).concat());
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    out
}

// ---- The user's own ----

fn folder() -> PathBuf {
    beside_program("sounds")
}

/// The names of the user's sounds.
pub fn own() -> Vec<String> {
    let files = std::fs::read_dir(folder()).into_iter().flatten().flatten();
    let mut list: Vec<String> = files.filter_map(|f| Some(f.file_name().to_str()?.strip_suffix(".wav")?.to_string())).collect();
    list.sort();
    list
}

pub fn file(name: &str) -> PathBuf {
    folder().join(format!("{name}.wav"))
}

/// What of a text can be a file's name, and does not mean one of the program's own sounds.
fn clean(name: &str) -> String {
    let fine: String = name.chars().filter(|c| !c.is_control() && !r#"\/:*?"<>|="#.contains(*c)).take(40).collect();
    let fine = fine.trim_matches(['.', ' ']);
    if fine.is_empty() || [TROPHY, SOFT].contains(&fine) { tr("صوت").to_string() } else { fine.to_string() }
}

/// This name, or with a number behind it if there is such a sound already.
fn free(name: &str) -> String {
    let name = clean(name);
    (1..).map(|n| if n == 1 { name.clone() } else { format!("{name} {n}") }).find(|n| !file(n).exists()).unwrap()
}

/// Makes a sound of any file with sound in it. Returns its name.
pub fn add(from: &Path) -> Result<String, String> {
    std::fs::create_dir_all(folder()).map_err(|e| e.to_string())?;
    let name = free(&from.file_stem().unwrap_or_default().to_string_lossy());
    // The silence many files begin with would make every sound late.
    let quiet = "silenceremove=start_periods=1:start_threshold=-50dB";
    let (from, to) = (from.to_string_lossy(), file(&name));
    let how = ["-i", &from, "-vn", "-t", LONGEST, "-af", quiet, "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le", "-f", "wav"];
    let args = how.iter().map(|a| a.to_string()).chain([to.to_string_lossy().into_owned()]).collect();
    let done = export::ffmpeg(args, &folder(), |_| true).and_then(|_| load(&name, 100));
    if done.is_err() {
        let _ = std::fs::remove_file(&to);
    }
    done.map(|_| name)
}

/// Returns the name it has now.
pub fn rename(old: &str, new: &str) -> Result<String, String> {
    if clean(new) == old {
        return Ok(old.into());
    }
    let new = free(new);
    std::fs::rename(file(old), file(&new)).map_err(|e| e.to_string())?;
    Ok(new)
}

/// The two channels of a file from `add`.
fn read(bytes: &[u8]) -> Option<Vec<i16>> {
    let number = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize);
    let (mut at, mut right) = (12, false);
    loop {
        let (kind, size) = (bytes.get(at..at + 4)?, number(at + 4)?);
        match kind {
            b"fmt " => right = number(at + 8)? == 0x2_0001 && number(at + 12)? == RATE && number(at + 20)? >> 16 == 16,
            b"data" if right => {
                let data = &bytes[at + 8..bytes.len().min(at + 8 + size)];
                return Some(data.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect());
            }
            _ => {}
        }
        at += 8 + size + size % 2;
    }
}

fn load(name: &str, volume: u32) -> Result<Vec<i16>, String> {
    let bytes = std::fs::read(file(name)).map_err(|e| e.to_string())?;
    let mut s = read(&bytes).unwrap_or_default();
    let most = s.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    if most == 0 {
        return Err(tr("ما فيه صوت بهذا الملف.").into());
    }
    // Every file becomes as loud as the program's own sounds, however loud it was made.
    let times = peak(volume) * 32767.0 / most as f32;
    s.iter_mut().for_each(|s| *s = (*s as f32 * times) as i16);
    Ok(s)
}

// ---- Playing ----

/// Plays the sound with this name. One that is still playing makes way at once.
// shortcut: while a call is open its app is what the game track leaves out, so these sounds are in
// that track, softly. Windows can leave out only one program per track.
pub fn play(when: When, name: &str, volume: u32) {
    /// Windows reads from here for as long as it plays.
    static NOW: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    static LAST: AtomicU32 = AtomicU32::new(0);
    let turn = LAST.fetch_add(1, SeqCst) + 1;
    let name = name.to_string();
    std::thread::spawn(move || {
        let notes = soft(match when {
            When::Saved => &[523.3, 784.0],
            When::Start => &[440.0, 587.3],
            When::Stop => &[587.3, 440.0],
            When::Error => &[329.6, 261.6],
        });
        let new = match name.as_str() {
            TROPHY => wav(&samples(&BELLS, volume), 1),
            // Without its file it is still better to hear something.
            _ => load(&name, volume).map_or_else(|_| wav(&samples(&notes, volume), 1), |s| wav(&s, 2)),
        };
        let mut now = NOW.lock().unwrap();
        if LAST.load(SeqCst) == turn {
            let _ = unsafe { PlaySoundW(PCWSTR(new.as_ptr() as _), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
            *now = new;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_soft() {
        let notes = soft(&[329.6, 261.6]);
        let loudest = |v| samples(&notes, v).iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(loudest(100) < 9830);
        assert!((1..loudest(100)).contains(&loudest(50)));
        assert_eq!(loudest(0), 0);
        // Beginning or ending in the middle of a wave would click.
        let s = samples(&notes, 100);
        assert_eq!((s[0], s[s.len() - 1].abs() < 20), (0, true));
        assert!(samples(&BELLS, 100).iter().all(|s| s.unsigned_abs() < 9830));
        assert!(s.windows(2).all(|w| (w[1] as i32 - w[0] as i32).abs() < 1000));
    }

    #[test]
    fn files_of_the_user() {
        assert_eq!(read(&wav(&[1, -2, 3, 4], 2)), Some(vec![1, -2, 3, 4]));
        // One channel, cut short, or no sound at all.
        let whole = wav(&[1, 2], 2);
        for bad in [&wav(&[1, 2], 1)[..], &whole[..30], b"RIFF", b""] {
            assert_eq!(read(bad), None);
        }
        assert_eq!((clean(" a/b\\..: "), clean("..").is_empty(), clean(TROPHY) == TROPHY), ("ab".into(), false, false));
    }
}
