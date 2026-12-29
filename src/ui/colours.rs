//! Choosing a colour: a row of ready ones, and any other from a field or by its number.
use crate::ui::gfx::*;
use crate::ui::*;

/// How much room the field needs.
pub const FIELD: f32 = 132.0;

const RAINBOW: [u32; 7] = [0xff0000, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0xff00ff, 0xff0000];

/// The open field: where it belongs, its colour as hue, saturation and brightness, and the number
/// that is being typed. The colour alone would forget the hue of a grey.
pub struct Picking {
    id: u64,
    hsv: [f32; 3],
    typed: String,
}

impl Ui {
    pub fn picking(&self, name: &str) -> bool {
        self.picking.as_ref().is_some_and(|p| p.id == id(name, 0))
    }

    /// The ready colours from the right, then one that opens the field. Returns the one clicked.
    pub fn swatches(&mut self, name: &str, mut row: Rect, ready: &[u32], now: u32) -> Option<u32> {
        let step = row.w / (ready.len() + 1) as f32;
        let mut new = None;
        for (k, c) in ready.iter().enumerate() {
            let (r, k) = (row.right(step), id(name, k + 10));
            let h = self.hit(k, r);
            let t = self.ease(k, h.hover as u8 as f32);
            self.swatch(r, now == *c, |g, m| g.fill(m.pad(-t, -t), 14.0, rgb(*c)));
            if h.clicked {
                (new, self.picking) = (Some(*c), None);
            }
        }
        let own = !ready.contains(&now);
        let h = self.hit(id(name, 1), row);
        let ink = if !own || dark(rgb(now)) { rgb(0xffffff) } else { rgb(0x17130c) };
        self.swatch(row, own, |g, m| {
            if own {
                g.fill(m, 14.0, rgb(now))
            } else {
                g.across(m, 14.0, &RAINBOW.map(rgb))
            }
            g.icon(m, if h.hover { '\u{e70f}' } else { '\u{e710}' }, 11.0, ink);
        });
        if h.clicked {
            let open = self.picking(name);
            self.picking = (!open).then(|| Picking { id: id(name, 0), hsv: hsv(now), typed: String::new() });
            self.again = true;
        }
        new
    }

    fn swatch(&self, r: Rect, mine: bool, fill: impl FnOnce(&Canvas, Rect)) {
        let m = r.middle(24.0, 24.0);
        fill(self.g(), m);
        self.g().frame(m, 12.0, 1.0, self.th.line);
        if mine {
            self.g().frame(r.middle(32.0, 32.0), 16.0, 2.5, self.th.text);
        }
    }

    /// The field for any colour. Returns the new one while it changes, and whether it was let go.
    pub fn field(&mut self, name: &str, r: Rect, now: u32) -> Option<(u32, bool)> {
        let th = self.th;
        let mut p = self.picking.take_if(|p| p.id == id(name, 0))?;
        if number(p.hsv) != now {
            p.hsv = hsv(now);
        }
        let mut r = r.pad(0.0, 6.0);
        let mut side = r.right(104.0);
        r.right(12.0);
        let bar = r.bottom(18.0);
        r.bottom(10.0);
        let mut new = None;

        let h = self.hit(id(name, 2), r);
        if h.held {
            let part = |v: f32| v.clamp(0.0, 1.0);
            (p.hsv[1], p.hsv[2]) = (part((self.input.x - r.x) / r.w), 1.0 - part((self.input.y - r.y) / r.h));
            new = Some(self.input.released);
        }
        let h = self.hit(id(name, 3), bar);
        if h.held {
            p.hsv[0] = ((self.input.x - bar.x) / bar.w).clamp(0.0, 0.999);
            new = Some(self.input.released);
        }
        let (g, black, white) = (self.g(), rgb(0), rgb(0xffffff));
        g.across(r, 9.0, &[white, rgb(number([p.hsv[0], 1.0, 1.0]))]);
        g.shade(r, 9.0, fade(black, 0.0), black);
        g.across(bar, 9.0, &RAINBOW.map(rgb));
        let knob = |x: f32, y: f32, c: u32| {
            g.circle(x, y, 9.0, fade(black, 0.35));
            g.circle(x, y, 8.0, white);
            g.circle(x, y, 5.5, rgb(c));
        };
        g.clip(Rect { x: r.x - 10.0, w: r.w + 20.0, y: r.y - 10.0, h: r.h + 48.0 });
        knob(r.x + p.hsv[1] * r.w, r.y + (1.0 - p.hsv[2]) * r.h, number(p.hsv));
        knob(bar.x + p.hsv[0] * bar.w, bar.y + 9.0, number([p.hsv[0], 1.0, 1.0]));
        g.unclip();

        // The number, typed without a box of Windows: a text layer has one already, and there is only one.
        let entry = side.bottom(36.0);
        side.bottom(8.0);
        let h = self.hit(id(name, 4), entry);
        if h.clicked {
            p.typed.clear();
        }
        let here = self.focus == id(name, 4) && !self.blocked;
        if here && !self.input.ctrl {
            let digit = match self.input.key {
                Some(k @ (0x30..=0x39 | 0x41..=0x46)) => Some(k as u8 as char),
                Some(k @ 0x60..=0x69) => Some((k - 0x30) as u8 as char),
                _ => None,
            };
            if digit.is_some() || self.input.key == Some(VK_BACK.0) {
                self.input.key = None;
                match digit {
                    Some(c) => p.typed.push(c),
                    None => _ = p.typed.pop(),
                }
            }
            if p.typed.len() == 6 {
                p.hsv = hsv(u32::from_str_radix(&p.typed, 16).unwrap_or(now));
                p.typed.clear();
                new = Some(true);
            }
        } else {
            p.typed.clear();
        }
        let shown = number(p.hsv);
        self.g().fill(side, 9.0, rgb(shown));
        self.g().frame(side, 9.0, 1.0, th.line);
        self.g().fill(entry, 9.0, th.field);
        self.g().frame(entry, 9.0, if here { 1.5 } else { 1.0 }, if here { th.accent } else { th.line });
        let text = if p.typed.is_empty() { format!("#{shown:06X}") } else { format!("#{}", p.typed) };
        let ink = if p.typed.is_empty() && here { th.muted } else { th.text };
        self.g().text(entry, &text, font(14.0).bold(), Side::Center, ink);
        self.picking = Some(p);
        new.map(|done| (shown, done))
    }
}

/// Hue, saturation and brightness from 0 to 1.
fn hsv(c: u32) -> [f32; 3] {
    let c = rgb(c);
    let (most, least) = (c.r.max(c.g).max(c.b), c.r.min(c.g).min(c.b));
    let d = most - least;
    let hue = if d == 0.0 {
        0.0
    } else if most == c.r {
        ((c.g - c.b) / d).rem_euclid(6.0)
    } else if most == c.g {
        (c.b - c.r) / d + 2.0
    } else {
        (c.r - c.g) / d + 4.0
    };
    [hue / 6.0, if most == 0.0 { 0.0 } else { d / most }, most]
}

fn number([h, s, v]: [f32; 3]) -> u32 {
    let part = |n: f32| {
        let k = (n + h * 6.0).rem_euclid(6.0);
        ((v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0).round() as u32
    };
    part(5.0) << 16 | part(3.0) << 8 | part(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_come_back_as_they_were() {
        for c in (0..0x100_0000).step_by(4099).chain([0, 0xffffff, 0x808080, 0xff0000, 0x00ff00, 0x0000ff, 0xffb547]) {
            assert_eq!(number(hsv(c)), c, "{c:06x}");
        }
        assert!(dark(rgb(0x23262e)) && dark(rgb(0x0000ff)) && !dark(rgb(0xffb547)) && !dark(rgb(0xb99aff)));
    }
}
