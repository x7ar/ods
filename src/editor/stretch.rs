//! Plays sound faster or slower without making voices higher or lower: short pieces are taken from
//! places that lie closer together or further apart, each where it fits best to the one before it.
use std::collections::VecDeque;

/// Frames of one piece, 20 ms, and how far to look for a place that fits.
const PIECE: usize = 960;
const SEARCH: usize = 480;

pub struct Stretch {
    pub speed: f64,
    /// Interleaved stereo that is still needed, and the place in it that is played now.
    heard: Vec<f32>,
    at: f64,
    /// How the last piece would go on.
    tail: Vec<f32>,
}

impl Stretch {
    pub fn new(speed: f64) -> Stretch {
        Stretch { speed, heard: vec![], at: 0.0, tail: vec![] }
    }

    /// After a jump.
    pub fn clear(&mut self) {
        *self = Stretch::new(self.speed);
    }

    /// Frames that went in and cannot be heard in what came out yet.
    pub fn waiting(&self) -> f64 {
        self.heard.len() as f64 / 2.0 - self.at
    }

    pub fn push(&mut self, samples: &[f32], out: &mut VecDeque<f32>) {
        if self.speed == 1.0 {
            return out.extend(samples);
        }
        self.heard.extend(samples);
        while self.heard.len() / 2 >= self.at as usize + 2 * SEARCH + 2 * PIECE {
            // Looks from a little before the place it should be to a little after it.
            let from = (self.at as usize).saturating_sub(SEARCH);
            let best = if self.tail.is_empty() { self.at as usize } else { from + self.fit(from) };
            let piece = &self.heard[best * 2..][..PIECE * 4];
            let (now, next) = piece.split_at(PIECE * 2);
            if self.tail.is_empty() {
                out.extend(now);
            } else {
                let mixed = |(i, (old, new)): (usize, (&f32, &f32))| old + (new - old) * ((i / 2) as f32 / PIECE as f32);
                out.extend(self.tail.iter().zip(now).enumerate().map(mixed));
            }
            self.tail = next.to_vec();
            self.at += PIECE as f64 * self.speed;
            let old = (self.at as usize).saturating_sub(SEARCH).min(self.heard.len() / 2);
            self.heard.drain(..old * 2);
            self.at -= old as f64;
        }
    }

    /// How many frames after `from` it sounds most like the tail.
    fn fit(&self, from: usize) -> usize {
        // Every eighth frame of both channels says enough.
        let mono = |s: &[f32]| s.chunks_exact(2).map(|f| f[0] + f[1]).collect::<Vec<_>>();
        let (tail, all) = (mono(&self.tail), mono(&self.heard[from * 2..][..(2 * SEARCH + PIECE) * 2]));
        let like = |d: usize| {
            let pairs = || tail.iter().zip(&all[d..]).step_by(8);
            let power: f32 = pairs().map(|(_, b)| b * b).sum();
            pairs().map(|(a, b)| a * b).sum::<f32>() / (power + 1e-6).sqrt()
        };
        (0..2 * SEARCH).map(|d| (like(d), d)).max_by(|a, b| a.0.total_cmp(&b.0)).map_or(SEARCH, |b| b.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_the_length_but_not_the_pitch() {
        const RATE: usize = 48000;
        // Two seconds of a tone of 220 Hz, in pieces of the size the player uses.
        let tone: Vec<f32> =
            (0..RATE * 2).flat_map(|i| [(i as f32 * 220.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.5; 2]).collect();
        for speed in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0] {
            let (mut s, mut out) = (Stretch::new(speed), VecDeque::new());
            tone.chunks(2 * 479).for_each(|c| s.push(c, &mut out));
            let out: Vec<f32> = out.into_iter().step_by(2).collect();
            // What came out and what is still inside are together all that went in.
            let all = out.len() as f64 * speed + s.waiting();
            assert!((all - RATE as f64 * 2.0).abs() < 2.0, "{speed}: {all}");
            assert!(s.waiting() < 4000.0);
            let ups = out.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f64;
            let pitch = ups * RATE as f64 / out.len() as f64;
            assert!((pitch - 220.0).abs() < 4.0, "{speed}: {pitch} Hz");
            // The pieces fit together: no clicks, and nowhere quieter than it was.
            let step = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!(step < 0.02, "{speed}: a step of {step}");
            assert!(out.chunks_exact(480).all(|c| c.iter().fold(0.0f32, |m, v| m.max(v.abs())) > 0.45), "{speed}");
        }
    }
}
