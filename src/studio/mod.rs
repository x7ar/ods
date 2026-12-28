//! What is laid over a recorded picture: a camera, texts, pictures, the pressed keys, a 3D figure,
//! and boxes over programs that must not be seen. Without any of it a recording never comes here.
pub mod camera;
pub mod figure;
pub mod hide;
pub mod model;
pub mod music;
pub mod paint;

use crate::config::Config;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, RwLock};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Camera,
    Text,
    Image,
    Keys,
    Figure,
    Music,
}

impl Kind {
    pub const ALL: [(Kind, &str); 6] = [
        (Kind::Camera, "camera"),
        (Kind::Text, "text"),
        (Kind::Image, "image"),
        (Kind::Keys, "keys"),
        (Kind::Figure, "figure"),
        (Kind::Music, "music"),
    ];
}

/// How a text moves.
pub const STILL: u32 = 0;
pub const TO_LEFT: u32 = 1;
pub const TO_RIGHT: u32 = 2;
pub const PULSE: u32 = 3;
pub const TYPED: u32 = 4;

pub const INKS: [u32; 8] = [0xffffff, 0xffd84d, 0xff6b6b, 0x5cc8a0, 0x6db3ff, 0xff9f5a, 0xf59ac4, 0x23262e];

/// From this style on, a figure comes from a file: all of it, then its upper half, then its face.
pub const OWN: u32 = 4;

/// Place and size are fractions of the screen; the place is that of its middle.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// Counted from 1.
    pub screen: u32,
    pub kind: Kind,
    pub on: bool,
    pub x: f32,
    pub y: f32,
    /// Width, or for a text the height of its letters.
    pub size: f32,
    /// The camera's shape, the look of a text or a song, which keys, or which figure; see `OWN`.
    pub style: u32,
    /// How a text moves, or which motion of a figure's file, counted from 1.
    pub motion: u32,
    /// Index into `INKS`.
    pub ink: u32,
    /// How fast a text moves, from 0 to 1, or how far a figure from a file is turned; 0.5 is not at all.
    pub speed: f32,
    /// The camera's picture is mirrored.
    pub mirror: bool,
    /// The text, the file of the picture or the figure, or the camera's name (empty for the first one).
    pub text: String,
}

impl Layer {
    pub fn new(screen: u32, kind: Kind, text: &str) -> Layer {
        let (x, y, size) = match kind {
            Kind::Camera => (0.89, 0.81, 0.18),
            Kind::Text => (0.5, 0.1, 0.05),
            Kind::Image => (0.12, 0.16, 0.16),
            Kind::Keys => (0.14, 0.83, 0.24),
            Kind::Figure => (0.9, 0.8, 0.2),
            Kind::Music => (0.15, 0.9, 0.24),
        };
        let ink = if kind == Kind::Figure { 5 } else { 0 };
        Layer { screen, kind, on: true, x, y, size, style: 0, motion: STILL, ink, speed: 0.35, mirror: true, text: text.into() }
    }

    /// Whether it changes while the screen does not.
    pub fn moves(&self) -> bool {
        self.on
            && match self.kind {
                Kind::Image => false,
                Kind::Text => self.motion != STILL,
                _ => true,
            }
    }
}

/// `1;text;yes;0.5;0.1;0.05;0;0;0;0.35;yes;hello`, one after the other with `|` between them.
pub fn write(list: &[Layer]) -> String {
    let yes = |b| if b { "yes" } else { "no" };
    let one = |l: &Layer| {
        let kind = Kind::ALL.iter().find(|k| k.0 == l.kind).map_or("", |k| k.1);
        let text: String = l
            .text
            .chars()
            .map(|c| if matches!(c, '%' | '|' | '\n' | '\r') || c == ' ' { format!("%{:02x}", c as u32) } else { c.to_string() })
            .collect();
        format!(
            "{};{kind};{};{:.4};{:.4};{:.4};{};{};{};{:.2};{};{text}",
            l.screen,
            yes(l.on),
            l.x,
            l.y,
            l.size,
            l.style,
            l.motion,
            l.ink,
            l.speed,
            yes(l.mirror)
        )
    };
    list.iter().map(one).collect::<Vec<_>>().join(" | ")
}

pub fn read(text: &str) -> Option<Vec<Layer>> {
    let one = |t: &str| {
        let f: Vec<&str> = t.trim().splitn(12, ';').collect();
        let [screen, kind, on, x, y, size, style, motion, ink, speed, mirror, text] = f[..] else { return None };
        let part = |s: &str, low: f32, high: f32| Some(s.parse::<f32>().ok().filter(|v| v.is_finite())?.clamp(low, high));
        let yes = |s: &str| ["no", "yes"].iter().position(|w| *w == s).map(|i| i == 1);
        let plain = ["%7c", "|", "%0a", "\n", "%0d", "\r", "%20", " ", "%25", "%"];
        Some(Layer {
            screen: screen.parse().ok().filter(|s| (1..=24).contains(s))?,
            kind: Kind::ALL.iter().find(|k| k.1 == kind)?.0,
            on: yes(on)?,
            x: part(x, 0.0, 1.0)?,
            y: part(y, 0.0, 1.0)?,
            size: part(size, 0.01, 1.0)?,
            style: style.parse().ok()?,
            motion: motion.parse().ok()?,
            ink: ink.parse::<u32>().ok()?.min(INKS.len() as u32 - 1),
            speed: part(speed, 0.0, 1.0)?,
            mirror: yes(mirror)?,
            text: plain.chunks(2).fold(text.to_string(), |t, p| t.replace(p[0], p[1])),
        })
    };
    if text.trim().is_empty() { Some(vec![]) } else { text.split('|').map(one).collect() }
}

/// What captures lay over their pictures. It may change while they run.
#[derive(Default)]
pub struct Set {
    pub layers: Vec<Layer>,
    /// Programs that are covered.
    pub hidden: Vec<String>,
}

static SET: RwLock<Option<Arc<Set>>> = RwLock::new(None);
static CHANGES: AtomicU32 = AtomicU32::new(0);

pub fn set(cfg: &Config) {
    *SET.write().unwrap() = Some(Arc::new(Set { layers: cfg.layers.clone(), hidden: cfg.hidden.clone() }));
    CHANGES.fetch_add(1, Relaxed);
}

pub fn changes() -> u32 {
    CHANGES.load(Relaxed)
}

pub fn now() -> Arc<Set> {
    SET.read().unwrap().clone().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_survive_saving() {
        let mut list: Vec<_> = Kind::ALL.iter().map(|k| Layer::new(2, k.0, "")).collect();
        list[1].text = "أهلاً | 100%;\nسطر ثاني %20 ".into();
        list[2].text = "C:\\صور\\a b;c.png".into();
        (list[3].on, list[4].x) = (false, 0.25);
        assert_eq!(read(&write(&list)).as_ref(), Some(&list));
        assert_eq!(read(""), Some(vec![]));
        for bad in
            ["x", "1;text;yes", "0;text;yes;0;0;0;0;0;0;0;yes;a", "1;what;yes;0;0;0;0;0;0;0;yes;a", "1;text;yes;nan;0;0;0;0;0;0;yes;a"]
        {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
