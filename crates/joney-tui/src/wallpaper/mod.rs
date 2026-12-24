//! The living wallpaper behind a conversation.
//!
//! It is painted as a picture with eight dots to a cell, two across and four
//! down, which are square and may each be any colour. A cell can only show two
//! colours, so for each the best two are found, and the block character that
//! shares them out. A terminal without the newer block characters gets the old
//! quarter blocks, which are the same picture with half the rows.

pub mod scenes;

use std::f32::consts::{FRAC_PI_2, TAU};
use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::color::Rgb;
use crate::themes::Skin;

pub type Spot = (f32, f32);

/// Something to paint on. It is measured in dots unless a scene says otherwise.
pub struct Canvas {
    pub w: f32,
    pub h: f32,
    /// How many dots there are to the scene's own measure.
    unit: f32,
    wide: usize,
    tall: usize,
    dots: Vec<Rgb>,
}

impl Canvas {
    pub fn new(columns: usize, rows: usize, paper: Rgb) -> Canvas {
        let (wide, tall) = (columns * 2, rows * 4);
        Canvas { w: wide as f32, h: tall as f32, unit: 1.0, wide, tall, dots: vec![paper; wide * tall] }
    }

    /// Paint in steps of so many dots from here on.
    pub fn measure(&mut self, unit: f32) {
        self.unit = unit;
        (self.w, self.h) = (self.wide as f32 / unit, self.tall as f32 / unit);
    }

    /// Colour everything. The brush is told where each dot is.
    pub fn flood(&mut self, brush: impl Fn(f32, f32) -> (Rgb, f32) + Sync) {
        self.below(0.0, brush);
    }

    /// Colour everything from a height down. A big window is shared out between
    /// a few threads, because this is where the time goes.
    pub fn below(&mut self, top: f32, brush: impl Fn(f32, f32) -> (Rgb, f32) + Sync) {
        let (unit, wide) = (self.unit, self.wide);
        let first = ((top * unit).max(0.0) as usize).min(self.tall);
        let rows = self.tall - first;
        let row = |y: usize, dots: &mut [Rgb]| {
            for (x, dot) in dots.iter_mut().enumerate() {
                let (color, strength) = brush((x as f32 + 0.5) / unit, (y as f32 + 0.5) / unit);
                if strength > 0.0 {
                    *dot = dot.to(color, strength);
                }
            }
        };
        let dots = &mut self.dots[first * wide..];
        if rows * wide < 24_000 {
            dots.chunks_mut(wide).enumerate().for_each(|(i, dots)| row(first + i, dots));
            return;
        }
        let hands = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let each = rows.div_ceil(hands);
        std::thread::scope(|threads| {
            for (part, dots) in dots.chunks_mut(each * wide).enumerate() {
                let row = &row;
                threads.spawn(move || dots.chunks_mut(wide).enumerate().for_each(|(i, dots)| row(first + part * each + i, dots)));
            }
        });
    }

    /// Colour a rectangle.
    pub fn patch(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, brush: impl Fn(f32, f32) -> (Rgb, f32)) {
        let u = self.unit;
        let span = |a: f32, b: f32, most: usize| (a * u).floor().clamp(0.0, most as f32) as usize..(b * u).ceil().clamp(0.0, most as f32) as usize;
        for y in span(y0, y1, self.tall) {
            for x in span(x0, x1, self.wide) {
                let (color, strength) = brush((x as f32 + 0.5) / u, (y as f32 + 0.5) / u);
                if strength > 0.0 {
                    let dot = &mut self.dots[y * self.wide + x];
                    *dot = dot.to(color, strength);
                }
            }
        }
    }

    /// Colour one square of the scene's own measure.
    pub fn tint(&mut self, x: i32, y: i32, color: Rgb, strength: f32) {
        self.patch(x as f32, y as f32, x as f32 + 1.0, y as f32 + 1.0, |_, _| (color, strength));
    }

    /// An ellipse, turned by `turn` radians, with an edge one dot soft.
    pub fn blob(&mut self, (cx, cy): Spot, (rx, ry): Spot, turn: f32, color: Rgb, strength: f32) {
        let reach = rx.max(ry) + 1.0;
        let (s, c) = turn.sin_cos();
        let thin = rx.min(ry).max(0.3) * self.unit;
        self.patch(cx - reach, cy - reach, cx + reach, cy + reach, |x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let d = ((dx * c + dy * s) / rx).hypot((dy * c - dx * s) / ry);
            (color, strength * ((1.0 - d) * thin + 0.5).clamp(0.0, 1.0))
        });
    }

    /// Light that fades with distance.
    pub fn glow(&mut self, (cx, cy): Spot, r: f32, color: Rgb, strength: f32) {
        self.patch(cx - r, cy - r, cx + r, cy + r, |x, y| {
            let near = 1.0 - ((x - cx).hypot(y - cy) / r).min(1.0);
            (color, strength * near * near)
        });
    }

    /// One dot.
    pub fn dot(&mut self, x: f32, y: f32, color: Rgb, strength: f32) {
        let (x, y) = ((x * self.unit).floor(), (y * self.unit).floor());
        if x >= 0.0 && y >= 0.0 && x < self.wide as f32 && y < self.tall as f32 {
            let dot = &mut self.dots[y as usize * self.wide + x as usize];
            *dot = dot.to(color, strength);
        }
    }

    /// A line one dot wide.
    pub fn line(&mut self, from: Spot, to: Spot, color: Rgb, strength: f32) {
        let steps = ((to.0 - from.0).abs().max((to.1 - from.1).abs()) * self.unit).ceil().clamp(1.0, 4000.0);
        for i in 0..steps as usize {
            let t = i as f32 / steps;
            self.dot(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t, color, strength);
        }
    }

    /// Lines from each point to the next.
    pub fn trace(&mut self, points: impl IntoIterator<Item = Spot>, color: Rgb, strength: f32) {
        let mut last = None;
        for point in points {
            if let Some(from) = last {
                self.line(from, point, color, strength);
            }
            last = Some(point);
        }
    }

    /// Part of an ellipse, from one angle to another in turns, clockwise from the right.
    pub fn arc(&mut self, (cx, cy): Spot, (rx, ry): Spot, (a, b): Spot, color: Rgb, strength: f32) {
        let steps = (rx.max(ry) * (b - a).abs() * 7.0).ceil().clamp(6.0, 200.0) as usize;
        self.trace(
            (0..=steps).map(|i| {
                let (s, c) = ((a + (b - a) * i as f32 / steps as f32) * TAU).sin_cos();
                (cx + c * rx, cy + s * ry)
            }),
            color,
            strength,
        );
    }

    /// A limb: as thick as `thick.0` where it starts and `thick.1` where it ends.
    pub fn limb(&mut self, a: Spot, b: Spot, thick: Spot, color: Rgb, strength: f32) {
        let pad = thick.0.max(thick.1) * 0.5 + 1.0;
        let along = (b.0 - a.0, b.1 - a.1);
        let square = (along.0 * along.0 + along.1 * along.1).max(1e-4);
        let u = self.unit;
        self.patch(a.0.min(b.0) - pad, a.1.min(b.1) - pad, a.0.max(b.0) + pad, a.1.max(b.1) + pad, |x, y| {
            let p = (((x - a.0) * along.0 + (y - a.1) * along.1) / square).clamp(0.0, 1.0);
            let gap = (x - a.0 - along.0 * p).hypot(y - a.1 - along.1 * p);
            let half = (thick.0 + (thick.1 - thick.0) * p) * 0.5;
            (color, strength * ((half - gap) * u + 0.5).clamp(0.0, 1.0))
        });
    }

    /// A petal, a leaf or a fin: it swells to `wide` part of the way along, at
    /// `belly`, and comes to a point, going from one colour to the other.
    pub fn petal(&mut self, root: Spot, tip: Spot, wide: f32, belly: f32, colors: (Rgb, Rgb), strength: f32) {
        let (dx, dy) = (tip.0 - root.0, tip.1 - root.1);
        let long = dx.hypot(dy).max(0.01);
        let (dx, dy) = (dx / long, dy / long);
        let pad = wide * 0.5 + 1.0;
        let u = self.unit;
        self.patch(root.0.min(tip.0) - pad, root.1.min(tip.1) - pad, root.0.max(tip.0) + pad, root.1.max(tip.1) + pad, |x, y| {
            let (px, py) = (x - root.0, y - root.1);
            let p = (px * dx + py * dy) / long;
            if !(-0.05..=1.05).contains(&p) {
                return (colors.0, 0.0);
            }
            let p = p.clamp(0.0, 1.0);
            // a quarter turn up to the belly and another down to the tip
            let q = if p < belly { p / belly } else { 1.0 + (p - belly) / (1.0 - belly) };
            let half = (q * FRAC_PI_2).sin() * wide * 0.5;
            (colors.0.to(colors.1, p), strength * ((half - (py * dx - px * dy).abs()) * u + 0.4).clamp(0.0, 1.0))
        });
    }

    /// A hoop lying flat, seen from a little above.
    pub fn hoop(&mut self, (cx, cy): Spot, (rx, ry): Spot, thick: f32, color: Rgb, strength: f32) {
        let u = self.unit;
        self.patch(cx - rx - thick - 1.0, cy - ry - thick - 1.0, cx + rx + thick + 1.0, cy + ry + thick + 1.0, |x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let round = (dx / rx).hypot(dy / ry).max(1e-3);
            let gap = dx.hypot(dy) * (1.0 - 1.0 / round).abs();
            (color, strength * ((thick * 0.5 - gap) * u + 0.5).clamp(0.0, 1.0))
        });
    }

    /// The two colours that say most about a cell, and which dots have the first.
    fn cell(&self, column: usize, row: usize, fine: bool) -> (Rgb, Rgb, u8) {
        let at = |i: usize| self.dots[(row * 4 + i / 2) * self.wide + column * 2 + i % 2];
        let mut dots: [Rgb; 8] = std::array::from_fn(at);
        if !fine {
            for i in [0, 1, 4, 5] {
                let both = dots[i].to(dots[i + 2], 0.5);
                (dots[i], dots[i + 2]) = (both, both);
            }
        }
        let mean = |which: &dyn Fn(usize) -> bool| {
            let mut sum = (Rgb(0.0, 0.0, 0.0), 0.0f32);
            for (i, d) in dots.iter().enumerate().filter(|(i, _)| which(*i)) {
                let _ = i;
                sum = (Rgb(sum.0.0 + d.0, sum.0.1 + d.1, sum.0.2 + d.2), sum.1 + 1.0);
            }
            let n = sum.1.max(1.0);
            Rgb(sum.0.0 / n, sum.0.1 / n, sum.0.2 / n)
        };
        let middle = mean(&|_| true);
        // the eye is sharpest about green, and least so about blue
        let toward = |a: Rgb, b: Rgb| (a.0 - b.0, (a.1 - b.1) * 1.6, (a.2 - b.2) * 0.7);
        let far = dots.iter().map(|d| toward(*d, middle)).max_by(|a, b| {
            let size = |v: &(f32, f32, f32)| v.0 * v.0 + v.1 * v.1 + v.2 * v.2;
            size(a).total_cmp(&size(b))
        });
        let axis = far.unwrap_or_default();
        if axis.0.abs() + axis.1.abs() + axis.2.abs() < 5.0 {
            return (middle, middle, 0);
        }
        // split them across the direction they differ in, at the middle, and then
        // once more half way between the two halves
        let along = |c: Rgb, from: Rgb| {
            let v = toward(c, from);
            v.0 * axis.0 + v.1 * axis.1 + v.2 * axis.2
        };
        let (mut ink, mut ground, mut bits) = (middle, middle, 0u8);
        let mut cut = middle;
        for _ in 0..2 {
            bits = (0..8).filter(|i| along(dots[*i], cut) > 0.0).fold(0, |all, i| all | 1 << i);
            ink = mean(&|i| bits >> i & 1 == 1);
            ground = mean(&|i| bits >> i & 1 == 0);
            cut = ink.to(ground, 0.5);
        }
        (ink, ground, bits)
    }

    /// Put the painting in the window.
    fn show(&self, buf: &mut Buffer, area: Rect) {
        let fine = fine();
        for row in 0..area.height {
            for column in 0..area.width {
                let (ink, ground, bits) = self.cell(column.into(), row.into(), fine);
                let cell = &mut buf[(area.x + column, area.y + row)];
                cell.set_char(BLOCKS[usize::from(bits)]).set_fg(ink.into()).set_bg(ground.into());
            }
        }
    }
}

/// Whether this terminal draws the block characters that came with Unicode 16.
static FINE: OnceLock<bool> = OnceLock::new();

/// Say so rather than have it worked out, for a picture of joney or a test.
pub fn assume_octants(fine: bool) {
    let _ = FINE.set(fine);
}

/// Whether small blocks can be drawn here at all.
pub fn fine() -> bool {
    *FINE.get_or_init(knows_octants)
}

/// The character that fills these of a cell's eight dots.
pub fn block(bits: u8) -> char {
    BLOCKS[usize::from(bits)]
}

/// Which of a cell's eight dots a block character fills, if it is one.
pub fn bits(symbol: &str) -> Option<u8> {
    static BITS: LazyLock<HashMap<char, u8>> = LazyLock::new(|| (0..=255).map(|bits| (block(bits), bits)).collect());
    let mut letters = symbol.chars();
    match (letters.next()?, letters.next()) {
        (' ', None) => Some(0),
        (one, None) if !one.is_ascii() => BITS.get(&one).copied(),
        _ => None,
    }
}

fn knows_octants() -> bool {
    let var = |name: &str| std::env::var(name).unwrap_or_default().to_lowercase();
    if let Ok(asked) = std::env::var("JONEY_BLOCKS") {
        return asked != "old";
    }
    // these draw them themselves and do not look for them in a font
    let term = var("TERM") + &var("TERM_PROGRAM");
    !var("WT_SESSION").is_empty() || ["kitty", "ghostty", "wezterm", "foot"].iter().any(|t| term.contains(t))
}

/// The character for every way of filling eight dots, the first dot being the
/// lowest bit and the rest following as one reads.
static BLOCKS: LazyLock<[char; 256]> = LazyLock::new(|| {
    let mut all = ['\0'; 256];
    // those that had a character before the octants came
    for (quarters, c) in " ▘▝▀▖▌▞▛▗▚▐▜▄▙▟█".chars().enumerate() {
        let bits = (0..4).filter(|q| quarters >> q & 1 == 1).map(|q| [0b0101, 0b1010, 0b0101_0000, 0b1010_0000][q]);
        all[bits.sum::<usize>()] = c;
    }
    for (bits, c) in [
        (0x01, 0x1cea8), (0x02, 0x1ceab), (0x40, 0x1cea3), (0x80, 0x1cea0), (0x03, 0x1fb82),
        (0x14, 0x1fbe6), (0x28, 0x1fbe7), (0x3f, 0x1fb85), (0xc0, 0x2582), (0xfc, 0x2586),
    ] {
        all[bits] = char::from_u32(c).unwrap_or(' ');
    }
    // and the rest, which are in order
    let gaps = all.iter_mut().filter(|c| **c == '\0');
    gaps.zip('\u{1cd00}'..).for_each(|(gap, c)| *gap = c);
    all
});

/// Paint one of joney's own scenes over an area at `time`. `shown` is how far it
/// has faded in.
pub fn paint(buf: &mut Buffer, area: Rect, scene: scenes::Scene, skin: &Skin, time: f32, shown: f32) {
    let area = area.intersection(buf.area);
    if area.is_empty() {
        return;
    }
    let mut canvas = Canvas::new(area.width.into(), area.height.into(), skin.paper);
    if shown > 0.01 {
        scene(&mut canvas, time, skin);
        if shown < 1.0 {
            canvas.dots.iter_mut().for_each(|c| *c = skin.paper.to(*c, shown));
        }
    }
    canvas.show(buf, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes::{THEMES, Theme, Wall};

    /// The themes with a scene of joney's own.
    fn ours() -> impl Iterator<Item = (&'static Theme, scenes::Scene)> {
        THEMES.iter().filter_map(|t| if let Wall::Own(scene) = t.wall { Some((t, scene)) } else { None })
    }

    fn frame(theme: &Theme, scene: scenes::Scene, w: u16, h: u16, t: f32) -> Buffer {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        paint(&mut buf, area, scene, &Skin::of(theme), t, 1.0);
        buf
    }

    #[test]
    fn every_scene_paints_something_and_it_moves() {
        for (theme, scene) in ours() {
            let paper = Skin::of(theme).paper.into();
            let (a, b) = (frame(theme, scene, 90, 36, 50.0), frame(theme, scene, 90, 36, 52.0));
            let marked = a.content.iter().filter(|c| c.symbol() != " " || c.bg != paper).count();
            assert!(marked > 150, "{} painted {marked} cells", theme.name);
            assert!(a != b, "{} stands still", theme.name);
        }
    }

    #[test]
    fn every_scene_leaves_most_of_the_paper_calm() {
        // the wallpaper is behind words, so no theme may shout all over the window
        for (theme, scene) in ours() {
            let skin = Skin::of(theme);
            let mut canvas = Canvas::new(90, 36, skin.paper);
            scene(&mut canvas, 50.0, &skin);
            let loud = canvas.dots.iter().filter(|c| c.against(skin.paper) > 2.2).count() as f32;
            let share = loud / canvas.dots.len() as f32;
            assert!(share < 0.3, "{} is loud over {:.0}% of the window", theme.name, share * 100.0);
        }
    }

    #[test]
    fn any_window_and_any_time_is_safe() {
        for (theme, scene) in ours() {
            for (w, h) in [(1, 1), (2, 9), (34, 12), (220, 70)] {
                for t in [0.0, 7.3, 90_000.0] {
                    frame(theme, scene, w, h, t);
                }
            }
        }
    }

    #[test]
    fn a_dot_lands_where_it_was_put() {
        let mut c = Canvas::new(2, 1, crate::color::BLACK);
        c.dot(0.0, 0.0, crate::color::WHITE, 1.0);
        c.dot(3.5, 3.5, crate::color::WHITE, 1.0);
        assert_eq!((c.cell(0, 0, true).2, c.cell(1, 0, true).2), (0x01, 0x80));
    }

    #[test]
    fn every_block_has_its_own_character() {
        let mut all = BLOCKS.to_vec();
        assert_eq!((all[0xff], all[0x0f], all[0x04], all[0xfe]), ('█', '▀', '\u{1cd00}', '\u{1cde5}'));
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 256);
    }
}
