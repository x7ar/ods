//! The short, soft sounds that say what the program just did.
use windows::Win32::Media::Audio::*;
use windows::core::PCWSTR;

/// Notes in Hz, played one after the other, and how each of them sounds.
pub struct Sound {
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

pub static START: Sound = soft(&[440.0, 587.3]);
pub static STOP: Sound = soft(&[587.3, 440.0]);
pub static SAVED: Sound = soft(&[523.3, 784.0]);
pub static ERROR: Sound = soft(&[329.6, 261.6]);
/// Small bells going up, like an achievement on a console. Our own notes, not a recording of one.
pub static TROPHY: Sound = Sound {
    notes: &[659.3, 987.8, 1318.5, 1661.2],
    gap: 0.075,
    ring: 1.5,
    tones: &[(1.0, 1.0, 3.6), (2.0, 0.35, 5.0), (2.76, 0.16, 8.0), (5.4, 0.05, 16.0)],
    most: 3.4,
};

const RATE: usize = 48000;

/// Rounded, fading notes. Even at full volume they stay far below the loudest a file can be.
fn samples(sound: &Sound, volume: u32) -> Vec<i16> {
    let peak = 0.3 * (volume as f32 / 100.0).powi(2);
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

fn wav(samples: &[i16]) -> Vec<u8> {
    let bytes = samples.len() as u32 * 2;
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1u16, 1].map(u16::to_le_bytes).concat()); // PCM, one channel
    out.extend([RATE as u32, RATE as u32 * 2].map(u32::to_le_bytes).concat());
    out.extend([2u16, 16].map(u16::to_le_bytes).concat());
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    out
}

// shortcut: while a call is open its app is what the game track leaves out, so these sounds are in
// that track, softly. Windows can leave out only one program per track.
pub fn play(sound: &'static Sound, volume: u32) {
    std::thread::spawn(move || {
        let file = wav(&samples(sound, volume));
        let _ = unsafe { PlaySoundW(PCWSTR(file.as_ptr() as _), None, SND_MEMORY | SND_SYNC | SND_NODEFAULT) };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_soft() {
        let loudest = |v| samples(&SAVED, v).iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(loudest(100) < 9830);
        assert!((1..loudest(100)).contains(&loudest(50)));
        assert_eq!(loudest(0), 0);
        // Beginning or ending in the middle of a wave would click.
        let s = samples(&ERROR, 100);
        assert_eq!((s[0], s[s.len() - 1].abs() < 20), (0, true));
        assert!(samples(&TROPHY, 100).iter().all(|s| s.unsigned_abs() < 9830));
        assert!(s.windows(2).all(|w| (w[1] as i32 - w[0] as i32).abs() < 1000));
    }
}
