//! What is laid over a recorded picture: a camera, texts, pictures, the pressed keys, a 3D figure,
//! other windows, and boxes over programs that must not be seen. Without any of it a recording never
//! comes here.
pub mod camera;
pub mod figure;
pub mod hide;
pub mod model;
pub mod music;
pub mod pad;
pub mod paint;
pub mod tape;
pub mod window;

use crate::config::Config;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, RwLock};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Camera,
    Text,
    Image,
    Keys,
    /// A game controller.
    Pad,
    Figure,
    Music,
    /// The window of another program, or another screen.
    Window,
    Clock,
    Shape,
    /// A part of the screen that cannot be read.
    Blur,
}

impl Kind {
    pub const ALL: [(Kind, &str); 11] = [
        (Kind::Camera, "camera"),
        (Kind::Text, "text"),
        (Kind::Image, "image"),
        (Kind::Keys, "keys"),
        (Kind::Pad, "pad"),
        (Kind::Figure, "figure"),
        (Kind::Music, "music"),
        (Kind::Window, "window"),
        (Kind::Clock, "clock"),
        (Kind::Shape, "shape"),
        (Kind::Blur, "blur"),
    ];
}

/// How a text moves.
pub const STILL: u32 = 0;
pub const TO_LEFT: u32 = 1;
pub const TO_RIGHT: u32 = 2;
pub const PULSE: u32 = 3;
pub const TYPED: u32 = 4;

pub const INKS: [u32; 8] = [0xffffff, 0xffd84d, 0xff6b6b, 0x5cc8a0, 0x6db3ff, 0xff9f5a, 0xf59ac4, 0x23262e];

/// Set in an `ink` that is a colour of the user's own instead of an index.
const OWN_INK: u32 = 1 << 24;

pub fn colour(ink: u32, ready: &[u32]) -> u32 {
    if ink & OWN_INK != 0 { ink & 0xff_ffff } else { ready[(ink as usize).min(ready.len() - 1)] }
}

/// What to keep for a colour.
pub fn ink(colour: u32, ready: &[u32]) -> u32 {
    ready.iter().position(|c| *c == colour).map_or(OWN_INK | colour, |i| i as u32)
}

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
    /// Index into `INKS`, or a colour of the user's own; see `colour`.
    pub ink: u32,
    /// How fast a text moves, from 0 to 1, or how far a figure from a file is turned; 0.5 is not at all.
    pub speed: f32,
    /// The camera's picture is mirrored.
    pub mirror: bool,
    /// How solid it is, from 0 to 1.
    pub alpha: f32,
    /// Turned by this many degrees, clockwise.
    pub turn: f32,
    /// How round its corners are, up to 1. Nothing is what its kind usually has.
    pub round: Option<f32>,
    /// The width of the line around it, from 0 to 1.
    pub edge: f32,
    /// Its width by its height, if the user has chosen one.
    pub ratio: Option<f32>,
    /// The mouse does not move it.
    pub locked: bool,
    /// The text, the file of the picture or the figure, the camera's name (empty for the first one), or
    /// the program of a window, where `screen:2` is a whole screen.
    pub text: String,
}

impl Layer {
    pub fn new(screen: u32, kind: Kind, text: &str) -> Layer {
        let (x, y, size) = match kind {
            Kind::Camera => (0.89, 0.81, 0.18),
            Kind::Text => (0.5, 0.1, 0.05),
            Kind::Image => (0.12, 0.16, 0.16),
            Kind::Keys => (0.14, 0.83, 0.24),
            Kind::Pad => (0.12, 0.83, 0.18),
            Kind::Figure => (0.9, 0.8, 0.2),
            Kind::Music => (0.15, 0.9, 0.24),
            Kind::Window => (0.5, 0.5, 0.4),
            Kind::Clock => (0.88, 0.07, 0.045),
            Kind::Shape => (0.5, 0.5, 0.25),
            Kind::Blur => (0.5, 0.5, 0.25),
        };
        Layer {
            screen,
            kind,
            on: true,
            x,
            y,
            size,
            style: 0,
            motion: STILL,
            ink: if kind == Kind::Figure { 5 } else { 0 },
            speed: 0.35,
            mirror: true,
            alpha: 1.0,
            turn: 0.0,
            round: None,
            edge: if kind == Kind::Camera { 0.3 } else { 0.0 },
            ratio: None,
            locked: false,
            text: text.into(),
        }
    }

    /// Shows this file from now on.
    pub fn take(&mut self, file: String) {
        self.text = file;
        if self.kind == Kind::Figure {
            (self.style, self.motion, self.speed) = (self.style.max(OWN), 0, 0.5);
        }
    }

    /// Puts it at an edge, a corner or the middle: -1, 0 or 1 to the right and down. `size` is that
    /// of its box, as fractions of the screen.
    pub fn stand(&mut self, (x, y): (f32, f32), (w, h): (f32, f32)) {
        let at = |to: f32, size: f32, gap: f32| 0.5 + to * (0.5 - size / 2.0 - gap).max(0.0);
        (self.x, self.y) = (at(x, w, 0.012), at(y, h, 0.021));
    }

    /// Its shape is free, and what it shows is cut to it.
    pub fn free(&self) -> bool {
        matches!(self.kind, Kind::Camera | Kind::Image | Kind::Window | Kind::Shape | Kind::Blur)
    }

    /// The editor can still move it. The others are made of what was on the screen and must be in the
    /// recording itself, a blurred part above all.
    pub fn apart(&self) -> bool {
        !matches!(self.kind, Kind::Window | Kind::Blur)
    }

    /// Whether it changes while the screen does not.
    pub fn moves(&self) -> bool {
        self.on
            && match self.kind {
                Kind::Image => self.text.to_lowercase().ends_with(".gif"),
                Kind::Shape | Kind::Blur => false,
                Kind::Text => self.motion != STILL,
                _ => true,
            }
    }
}

/// `1;text;yes;0.5;0.1;0.05;0;0;0;0.35;yes/1/0/-/0/-/no;hello`, one after the other with `|` between them.
pub fn write(list: &[Layer]) -> String {
    let yes = |b| if b { "yes" } else { "no" };
    let maybe = |v: Option<f32>| v.map_or("-".to_string(), |v| format!("{v:.4}"));
    let one = |l: &Layer| {
        let kind = Kind::ALL.iter().find(|k| k.0 == l.kind).map_or("", |k| k.1);
        let text: String = l
            .text
            .chars()
            .map(|c| if matches!(c, '%' | '|' | '\n' | '\r') || c == ' ' { format!("%{:02x}", c as u32) } else { c.to_string() })
            .collect();
        format!(
            "{};{kind};{};{:.4};{:.4};{:.4};{};{};{};{:.2};{}/{:.2}/{:.1}/{}/{:.2}/{}/{};{text}",
            l.screen,
            yes(l.on),
            l.x,
            l.y,
            l.size,
            l.style,
            l.motion,
            l.ink,
            l.speed,
            yes(l.mirror),
            l.alpha,
            l.turn,
            maybe(l.round),
            l.edge,
            maybe(l.ratio),
            yes(l.locked)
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
        // Files from before 1.7 end with the first of these.
        let look: Vec<&str> = mirror.split('/').collect();
        let [mirror, alpha, turn, round, edge, ratio, locked] = look[..] else {
            let l = Layer::new(1, Kind::ALL.iter().find(|k| k.1 == kind)?.0, "");
            let edge = l.edge.to_string();
            let new = [screen, kind, on, x, y, size, style, motion, ink, speed, &format!("{mirror}/1/0/-/{edge}/-/no"), text];
            return if look.len() == 1 { read(&new.join(";"))?.pop() } else { None };
        };
        let maybe = |s: &str, low: f32, high: f32| if s == "-" { Some(None) } else { part(s, low, high).map(Some) };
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
            ink: ink.parse().ok()?,
            speed: part(speed, 0.0, 1.0)?,
            mirror: yes(mirror)?,
            alpha: part(alpha, 0.0, 1.0)?,
            turn: part(turn, -180.0, 180.0)?,
            round: maybe(round, 0.0, 1.0)?,
            edge: part(edge, 0.0, 1.0)?,
            ratio: maybe(ratio, 0.05, 20.0)?,
            locked: yes(locked)?,
            text: plain.chunks(2).fold(text.to_string(), |t, p| t.replace(p[0], p[1])),
        })
    };
    if text.trim().is_empty() { Some(vec![]) } else { text.split('|').map(one).collect() }
}

/// What captures lay over their pictures. It may change while they run.
#[derive(Default)]
pub struct Set {
    pub layers: Vec<Layer>,
    /// Recordings stay without layers that the editor can add; see `tape`.
    pub apart: bool,
    /// Programs that are covered.
    pub hidden: Vec<String>,
}

static SET: RwLock<Option<Arc<Set>>> = RwLock::new(None);
static CHANGES: AtomicU32 = AtomicU32::new(0);

pub fn set(cfg: &Config) {
    *SET.write().unwrap() = Some(Arc::new(Set { layers: cfg.layers.clone(), apart: cfg.layers_apart, hidden: cfg.hidden.clone() }));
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
        (list[3].on, list[4].x, list[1].ink) = (false, 0.25, ink(0xabcdef, &INKS));
        assert_eq!([list[1].ink, ink(INKS[3], &INKS), 99].map(|i| colour(i, &INKS)), [0xabcdef, INKS[3], INKS[7]]);
        (list[0].alpha, list[0].turn, list[0].round, list[0].ratio, list[0].locked) = (0.5, -90.0, Some(0.25), Some(1.5), true);
        assert_eq!(read(&write(&list)).as_ref(), Some(&list));
        assert_eq!(read(""), Some(vec![]));
        // As versions before 1.7 wrote it.
        let old = read("2;camera;yes;0.8900;0.8100;0.1800;0;0;0;0.35;yes;a;b").unwrap();
        assert_eq!(old, [Layer { text: "a;b".into(), ..Layer::new(2, Kind::Camera, "") }]);
        for bad in
            ["x", "1;text;yes", "0;text;yes;0;0;0;0;0;0;0;yes;a", "1;what;yes;0;0;0;0;0;0;0;yes;a", "1;text;yes;nan;0;0;0;0;0;0;yes;a"]
        {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
