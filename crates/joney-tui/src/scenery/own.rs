//! The scenes of joney's own eight looks. Each paints a whole picture for a moment in time
//! and remembers nothing, and janem's canvas shows it the way it shows its own.

use std::f32::consts::{PI, TAU};

use super::canvas;
use crate::looks::{Look, Scene};
use crate::theme::Token;

/// The colours a scene is painted with.
struct Skin {
    paints: [Rgb; 4],
    dim: Rgb,
}

/// Paint one of them over the whole canvas.
pub(super) fn paint(c: &mut canvas::Canvas, scene: Scene, t: f32) {
    let Some(look) = Look::ALL.into_iter().find(|look| look.recipe().scene == scene) else { return };
    let of = |hex: u32| Rgb(((hex >> 16) & 255) as f32, ((hex >> 8) & 255) as f32, (hex & 255) as f32);
    let [a, b, d, e, _] = look.recipe().pigments;
    let dim = match look.color(Token::Muted) {
        ratatui::style::Color::Rgb(r, g, b) => Rgb(r.into(), g.into(), b.into()),
        _ => WHITE,
    };
    let skin = Skin { paints: [a, b, d, e].map(of), dim };
    let paper = c.paper.map(|part| part * 255.0);
    let mut own = Canvas::new(c.w as usize / 2, c.h as usize / 4, Rgb(paper[0], paper[1], paper[2]));
    let scene = match scene {
        Scene::Doodle => doodle,
        Scene::Indigo => indigo,
        Scene::Firefly => firefly,
        Scene::Chai => chai,
        Scene::Jali => jali,
        Scene::Kites => kites,
        Scene::Marigold => marigold,
        _ => ember,
    };
    scene(&mut own, t, &skin);
    c.put(own.dots.iter().map(|dot| [dot.0 / 255.0, dot.1 / 255.0, dot.2 / 255.0]));
}

/// A colour, each part from 0 to 255. Fractions are kept so that slow fades do
/// not step.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rgb(f32, f32, f32);


impl Rgb {
    /// Step `t` of the way towards another colour.
    fn to(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        Rgb(
            self.0 + (other.0 - self.0) * t,
            self.1 + (other.1 - self.1) * t,
            self.2 + (other.2 - self.2) * t,
        )
    }
}

const WHITE: Rgb = Rgb(255.0, 255.0, 255.0);

type Spot = (f32, f32);

/// Something to paint on. It is measured in dots unless a scene says otherwise.
struct Canvas {
    w: f32,
    h: f32,
    /// How many dots there are to the scene's own measure.
    unit: f32,
    wide: usize,
    tall: usize,
    dots: Vec<Rgb>,
}

impl Canvas {
    fn new(columns: usize, rows: usize, paper: Rgb) -> Canvas {
        let (wide, tall) = (columns * 2, rows * 4);
        Canvas { w: wide as f32, h: tall as f32, unit: 1.0, wide, tall, dots: vec![paper; wide * tall] }
    }

    /// Paint in steps of so many dots from here on.
    fn measure(&mut self, unit: f32) {
        self.unit = unit;
        (self.w, self.h) = (self.wide as f32 / unit, self.tall as f32 / unit);
    }

    /// Colour everything. The brush is told where each dot is.
    fn flood(&mut self, brush: impl Fn(f32, f32) -> (Rgb, f32) + Sync) {
        self.below(0.0, brush);
    }

    /// Colour everything from a height down. A big window is shared out between
    /// a few threads, because this is where the time goes.
    fn below(&mut self, top: f32, brush: impl Fn(f32, f32) -> (Rgb, f32) + Sync) {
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
    fn patch(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, brush: impl Fn(f32, f32) -> (Rgb, f32)) {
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

    /// An ellipse, turned by `turn` radians, with an edge one dot soft.
    fn blob(&mut self, (cx, cy): Spot, (rx, ry): Spot, turn: f32, color: Rgb, strength: f32) {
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
    fn glow(&mut self, (cx, cy): Spot, r: f32, color: Rgb, strength: f32) {
        self.patch(cx - r, cy - r, cx + r, cy + r, |x, y| {
            let near = 1.0 - ((x - cx).hypot(y - cy) / r).min(1.0);
            (color, strength * near * near)
        });
    }

    /// One dot.
    fn dot(&mut self, x: f32, y: f32, color: Rgb, strength: f32) {
        let (x, y) = ((x * self.unit).floor(), (y * self.unit).floor());
        if x >= 0.0 && y >= 0.0 && x < self.wide as f32 && y < self.tall as f32 {
            let dot = &mut self.dots[y as usize * self.wide + x as usize];
            *dot = dot.to(color, strength);
        }
    }

    /// A line one dot wide.
    fn line(&mut self, from: Spot, to: Spot, color: Rgb, strength: f32) {
        let steps = ((to.0 - from.0).abs().max((to.1 - from.1).abs()) * self.unit).ceil().clamp(1.0, 4000.0);
        for i in 0..steps as usize {
            let t = i as f32 / steps;
            self.dot(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t, color, strength);
        }
    }

    /// Lines from each point to the next.
    fn trace(&mut self, points: impl IntoIterator<Item = Spot>, color: Rgb, strength: f32) {
        let mut last = None;
        for point in points {
            if let Some(from) = last {
                self.line(from, point, color, strength);
            }
            last = Some(point);
        }
    }

}

/// A fixed roll of the dice for thing number `n`, roll number `k`: 0 to 1.
fn roll(n: usize, k: usize) -> f32 {
    let mut v = (n as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (k as u64 + 7).wrapping_mul(0xd6e8_feb8_6659_fd93);
    v = (v ^ (v >> 32)).wrapping_mul(0xd6e8_feb8_6659_fd93);
    ((v ^ (v >> 29)) & 0xff_ffff) as f32 / 16_777_215.0
}

/// 0 below `a`, 1 above `b`, and an even curve between. Works backwards too.
fn ramp(a: f32, b: f32, v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Smooth random hills, 0 to 1, about one to a unit.
fn hills(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let corner = |dx: f32, dy: f32| roll((ix + dx + 9000.0) as usize, (iy + dy + 9000.0) as usize);
    let (u, v) = (ramp(0.0, 1.0, x - ix), ramp(0.0, 1.0, y - iy));
    let top = corner(0.0, 0.0) * (1.0 - u) + corner(1.0, 0.0) * u;
    let low = corner(0.0, 1.0) * (1.0 - u) + corner(1.0, 1.0) * u;
    top * (1.0 - v) + low * v
}

/// How many of something suits a window this size.
fn crowd(c: &Canvas, room: f32, least: usize, most: usize) -> usize {
    ((c.w * c.h / room) as usize).clamp(least, most)
}

fn sway(t: f32, x: f32) -> f32 {
    (t * 0.9 + x * 0.07).sin() * 0.7 + (t * 0.37 - x * 0.03).sin() * 0.6
}

// ---- ember -----------------------------------------------------------------

fn ember(c: &mut Canvas, t: f32, s: &Skin) {
    c.measure(2.0);
    let [orange, gold, red, dark] = s.paints;
    let h = c.h;
    let bed = (h * 0.21).min(16.0);
    c.flood(|x, y| {
        let up = (h - y) / bed;
        if up > 1.6 {
            return (dark, 0.0);
        }
        let lick = hills(x * 0.16, y * 0.16 + t * 0.9) * 0.65 + hills(x * 0.4 + 5.0, y * 0.3 + t * 1.7) * 0.35;
        let heat = (lick * 1.35 - up * 0.95).max(0.0);
        let color = dark.to(red, ramp(0.0, 0.4, heat)).to(orange, ramp(0.3, 0.75, heat)).to(gold, ramp(0.7, 1.1, heat));
        (color, ramp(0.0, 0.5, heat) * 0.85)
    });
    for n in 0..crowd(c, 95.0, 14, 90) {
        let life = 5.0 + roll(n, 1) * 7.0;
        let beat = t / life + roll(n, 2);
        let (turn, age) = (beat.floor() as usize, beat.fract());
        let x = roll(n + turn * 13, 3) * c.w + (t * 1.3 + n as f32).sin() * (1.0 + age * 3.0) + age * 5.0;
        let y = h - age.powf(0.85) * h * (0.45 + roll(n, 4) * 0.6);
        let lit = (1.0 - age).powf(0.7) * (0.7 + 0.3 * (t * 9.0 + n as f32 * 3.0).sin());
        if n % 6 == 0 {
            c.glow((x, y), 3.4, orange, lit * 0.5);
        }
        c.dot(x, y, red.to(gold, 1.0 - age), lit);
        c.dot(x + 0.5, y, red.to(gold, 1.0 - age), lit);
    }
}

// ---- doodle ----------------------------------------------------------------

fn doodle(c: &mut Canvas, t: f32, s: &Skin) {
    c.measure(2.0);
    let [quiet, bright, light, gold] = s.paints;
    let (across, down) = (15.0, 13.0);
    let columns = (c.w / across) as usize + 2;
    // one drawing at a time is picked out, and the pick wanders
    for row in 0..(c.h / down) as usize + 2 {
        for column in 0..columns {
            let n = row * 57 + column;
            let x = column as f32 * across + if row % 2 == 0 { 0.0 } else { across / 2.0 } + (roll(n, 1) - 0.5) * 3.0;
            let y = row as f32 * down + (roll(n, 2) - 0.5) * 3.0;
            let wave = (t * 0.8 - x * 0.045 - y * 0.06 + roll(n, 4) * 1.5).sin();
            let lit = ramp(0.75, 1.0, wave);
            let ink = quiet.to(if n % 5 == 0 { gold } else { light }, lit * 0.9).to(bright, 0.12);
            let tilt = (roll(n, 3) - 0.5) * 0.7 + lit * (t * 5.0).sin() * 0.12;
            sketch(c, (x, y), tilt, 1.0 + lit * 0.12, (n * 7 + row * 3) % 9, ink, 0.62 + lit * 0.38);
        }
    }
}

/// Small line drawings, each about eight units wide and centred on nought.
fn sketch(c: &mut Canvas, at: (f32, f32), tilt: f32, size: f32, kind: usize, ink: Rgb, strength: f32) {
    let (sin, cos) = tilt.sin_cos();
    let place = |(x, y): (f32, f32)| (at.0 + (x * cos - y * sin) * size, at.1 + (x * sin + y * cos) * size);
    let mut path = |points: &[(f32, f32)]| c.trace(points.iter().map(|p| place(*p)), ink, strength);
    let ring = |cx: f32, cy: f32, rx: f32, ry: f32, a: f32, b: f32| -> Vec<(f32, f32)> {
        (0..=18)
            .map(|i| {
                let (s, k) = ((a + (b - a) * i as f32 / 18.0) * TAU).sin_cos();
                (cx + k * rx, cy + s * ry)
            })
            .collect()
    };
    match kind {
        // a heart
        0 => path(&(0..=26).map(|i| {
            let a = i as f32 / 26.0 * TAU;
            (3.5 * a.sin().powi(3), -(2.9 * a.cos() - 1.1 * (2.0 * a).cos() - 0.45 * (3.0 * a).cos()))
        }).collect::<Vec<_>>()),
        // a cup with something hot in it
        1 => {
            path(&[(-3.0, -1.0), (-2.4, 3.2), (1.6, 3.2), (2.2, -1.0), (-3.0, -1.0)]);
            path(&ring(2.4, 0.8, 1.6, 1.3, -0.22, 0.25));
            path(&[(-1.4, -2.2), (-0.8, -3.2), (-1.4, -4.2)]);
            path(&[(0.6, -2.2), (1.2, -3.2), (0.6, -4.2)]);
        }
        // a paper plane
        2 => {
            path(&[(-4.0, 0.2), (4.0, -3.4), (1.2, 3.6), (-0.8, 1.2), (-4.0, 0.2)]);
            path(&[(4.0, -3.4), (-0.8, 1.2), (-0.6, 3.6)]);
        }
        // a speech bubble with three dots
        3 => {
            path(&[(-3.6, -2.8), (3.6, -2.8), (4.2, -2.0), (4.2, 1.2), (3.6, 2.0), (-0.8, 2.0), (-2.8, 3.8), (-2.6, 2.0), (-3.6, 2.0), (-4.2, 1.2), (-4.2, -2.0), (-3.6, -2.8)]);
            for x in [-1.8, 0.0, 1.8] {
                path(&[(x, -0.4), (x + 0.3, -0.4)]);
            }
        }
        // two notes joined
        4 => {
            path(&[(-1.6, 2.6), (-1.6, -3.0), (2.8, -3.8), (2.8, 1.8)]);
            path(&ring(-2.5, 2.8, 1.1, 0.8, 0.0, 1.0));
            path(&ring(1.9, 2.0, 1.1, 0.8, 0.0, 1.0));
        }
        // a star
        5 => path(&(0..=10).map(|i| {
            let (a, r) = (i as f32 / 10.0 * TAU - PI / 2.0, if i % 2 == 0 { 4.0 } else { 1.7 });
            (a.cos() * r, a.sin() * r)
        }).collect::<Vec<_>>()),
        // a camera
        6 => {
            path(&[(-4.0, -1.8), (-1.8, -1.8), (-1.0, -3.0), (1.2, -3.0), (2.0, -1.8), (4.0, -1.8), (4.0, 3.0), (-4.0, 3.0), (-4.0, -1.8)]);
            path(&ring(0.1, 0.6, 1.6, 1.6, 0.0, 1.0));
        }
        // a cat
        7 => {
            path(&[(-3.0, -0.6), (-3.2, -4.0), (-1.2, -2.6), (1.2, -2.6), (3.2, -4.0), (3.0, -0.6)]);
            path(&ring(0.0, 0.0, 3.2, 3.0, 0.0, 0.5));
            path(&[(-1.3, -0.4), (-1.3, 0.1)]);
            path(&[(1.3, -0.4), (1.3, 0.1)]);
            path(&[(-0.6, 1.4), (0.0, 1.0), (0.6, 1.4)]);
        }
        // a moon
        _ => {
            path(&ring(0.0, 0.0, 3.5, 3.5, 0.12, 0.88));
            path(&ring(1.9, 0.0, 2.5, 2.6, 0.21, 0.79));
        }
    }
}

// ---- indigo ----------------------------------------------------------------

fn indigo(c: &mut Canvas, t: f32, s: &Skin) {
    c.measure(2.0);
    let [mid, pale, mustard, dark] = s.paints;
    let (across, down) = (18.0, 16.0);
    for row in 0..(c.h / down) as usize + 2 {
        for column in 0..(c.w / across) as usize + 2 {
            let n = row * 41 + column;
            // a printer never sets the block down in quite the same place twice
            let x = column as f32 * across + if row % 2 == 1 { across / 2.0 } else { 0.0 } + (roll(n, 1) - 0.5) * 0.8;
            let y = row as f32 * down + (roll(n, 2) - 0.5) * 0.8;
            let warm = ramp(0.55, 1.0, (t * 0.55 - x * 0.03 - y * 0.05).sin());
            let ink = mid.to(pale, warm);
            c.blob((x, y), (6.2, 6.2), 0.0, dark, 0.55 + warm * 0.2);
            for petal in 0..8 {
                let a = petal as f32 / 8.0 * TAU + warm * 0.1;
                let tip = (x + a.cos() * 5.2, y + a.sin() * 5.2);
                for side in [-0.34, 0.34] {
                    let hip = (x + (a + side).cos() * 3.4, y + (a + side).sin() * 3.4);
                    c.trace([(x + a.cos() * 1.5, y + a.sin() * 1.5), hip, tip], ink, 0.6 + warm * 0.4);
                }
            }
            c.blob((x, y), (1.0, 1.0), 0.0, mustard, 0.55 + warm * 0.45);
            // and a sprig in the gap
            let (gx, gy) = (x + across / 2.0, y);
            c.trace([(gx, gy - 2.4), (gx + 1.4, gy), (gx, gy + 2.4), (gx - 1.4, gy), (gx, gy - 2.4)], mid, 0.6);
        }
    }
}

// ---- firefly ---------------------------------------------------------------

fn firefly(c: &mut Canvas, t: f32, s: &Skin) {
    c.measure(2.0);
    let [glow, grass, shade, heart] = s.paints;
    let (w, h) = (c.w, c.h);
    c.flood(|x, y| (shade, ramp(h * 0.55, h, y) * 0.65 + hills(x * 0.05, y * 0.06) * 0.12));
    for n in 0..(w * 1.1) as usize {
        let x = roll(n, 1) * w;
        let tall = (h * 0.1 + roll(n, 2).powi(2) * h * 0.24).min(22.0);
        let lean = (roll(n, 3) - 0.5) * 4.0 + sway(t, x) * tall * 0.1;
        c.trace(
            (0..=6).map(|i| {
                let k = i as f32 / 6.0;
                (x + lean * k * k, h - tall * k)
            }),
            shade.to(grass, roll(n, 4)),
            0.5 + roll(n, 5) * 0.4,
        );
    }
    for n in 0..crowd(c, 230.0, 6, 34) {
        let k = n as f32;
        let a = t * (0.16 + roll(n, 6) * 0.12) + roll(n, 7) * 60.0;
        let at = (
            w * (0.5 + 0.48 * (a + k).sin() * (a * 0.53 + k * 2.0).cos()) + (a * 5.0).sin() * 1.2,
            h * (0.5 + 0.44 * (a * 0.8 + k * 3.1).sin()) + (a * 4.0).cos(),
        );
        // two blinks and a long dark
        let beat = (t * 0.28 + roll(n, 8)).fract() * 5.0;
        let lit = ramp(0.45, 0.0, (beat - 0.5).abs()).max(ramp(0.5, 0.0, (beat - 1.5).abs()));
        if lit > 0.02 {
            c.glow(at, 5.2, glow, lit * 0.55);
            c.blob(at, (0.7, 0.7), 0.0, heart, lit);
        }
    }
}

// ---- chai ------------------------------------------------------------------

fn chai(c: &mut Canvas, t: f32, s: &Skin) {
    c.measure(2.0);
    let [clay, brown, steam, tan] = s.paints;
    let (w, h) = (c.w, c.h);
    let shelf = h - 2.0;
    c.patch(0.0, shelf, w, h, |x, _| (brown, 0.55 + hills(x * 0.3, 1.0) * 0.2));
    let gap = 21.0;
    let cups = ((w - 6.0) / gap).max(1.0) as usize;
    for n in 0..cups {
        let x = (n as f32 + 0.5) * w / cups as f32 + (roll(n, 1) - 0.5) * 4.0;
        let (tall, top, foot) = (7.0 + roll(n, 2) * 2.0, 4.2, 2.7);
        // the steam goes first, so the cup stands in front of it
        c.patch(x - 9.0, 0.0, x + 9.0, shelf - tall, |px, py| {
            let up = (shelf - tall - py) / (h * 0.62);
            if up > 1.0 {
                return (steam, 0.0);
            }
            let mut much = 0.0f32;
            for wisp in 0..3 {
                let j = wisp as f32 - 1.0;
                let line = x + j * 2.0 + (py * 0.23 + t * 1.1 + j * 2.0 + n as f32).sin() * (0.4 + up * 3.4) + (py * 0.09 + t * 0.4).sin() * up * 2.5;
                much = much.max(ramp(0.9 + up * 1.6, 0.0, (px - line).abs()));
            }
            (steam, much * ramp(0.0, 0.07, up) * (1.0 - up).powf(1.3) * (0.6 + 0.4 * hills(px * 0.2, py * 0.12 + t * 0.9)))
        });
        c.patch(x - 6.0, shelf - tall, x + 6.0, shelf, |px, py| {
            let k = (shelf - py) / tall;
            let half = foot + (top - foot) * k.powf(0.7);
            let off = (px - x) / half;
            let ridge = if (0.55..0.68).contains(&k) { 0.3 } else { 0.0 };
            let tone = clay.to(brown, ramp(-0.1, 1.0, off) * 0.65 + ridge).to(tan, ramp(-0.2, -0.9, off) * 0.6);
            (tone, ramp(half + 0.4, half - 0.4, (px - x).abs()))
        });
        c.blob((x, shelf - tall), (top, 0.95), 0.0, tan, 1.0);
        c.blob((x, shelf - tall + 0.1), (top - 0.9, 0.6), 0.0, brown, 0.85);
    }
}

// ---- jali ------------------------------------------------------------------

fn jali(c: &mut Canvas, t: f32, s: &Skin) {
    c.measure(2.0);
    let [stone, sun, deep, soft] = s.paints;
    let size = 17.0;
    let span = c.w + c.h + 70.0;
    let bright = move |x: f32, y: f32| {
        // three beams, wide and slow, like clouds passing
        (0..3).map(|i| {
            let at = (t * 3.2 + i as f32 * span / 3.0) % span - 35.0;
            (-((x + y * 0.8 - at) / 12.0).powi(2)).exp()
        }).fold(0.0f32, f32::max)
    };
    c.flood(|x, y| {
        // light lands on the floor through the eight-pointed holes
        let (u, v) = ((x + size / 2.0).rem_euclid(size) - size / 2.0, (y + size / 2.0).rem_euclid(size) - size / 2.0);
        let square = u.abs().max(v.abs());
        let turned = (u.abs() + v.abs()) / 2f32.sqrt();
        let hole = ramp(5.0, 4.2, square.min(turned));
        let light = bright(x, y);
        (soft.to(sun, light.max(0.15) * hole), hole * (0.28 + light * 0.72) + (1.0 - hole) * 0.12)
    });
    let star = |c: &mut Canvas, x: f32, y: f32, r: f32, ink: Rgb, much: f32| {
        c.trace((0..=16).map(|i| {
            let (a, d) = (i as f32 / 16.0 * TAU, if i % 2 == 0 { r * 1.414 } else { r * 1.082 });
            (x + a.cos() * d, y + a.sin() * d)
        }), ink, much);
    };
    for row in 0..(c.h / size) as usize + 2 {
        for column in 0..(c.w / size) as usize + 2 {
            let (x, y) = (column as f32 * size, row as f32 * size);
            let light = bright(x, y);
            let ink = stone.to(deep, 0.35 + light * 0.4);
            star(c, x, y, 4.6, ink, 0.75);
            let r = 1.414 * 4.6;
            c.line((x + r, y), (x + size - r, y), ink, 0.75);
            c.line((x, y + r), (x, y + size - r), ink, 0.75);
            let (mx, my) = (x + size / 2.0, y + size / 2.0);
            c.trace([(mx, my - 3.2), (mx + 3.2, my), (mx, my + 3.2), (mx - 3.2, my), (mx, my - 3.2)], ink, 0.65);
        }
    }
}

// ---- kites -----------------------------------------------------------------

fn kites(c: &mut Canvas, t: f32, s: &Skin) {
    c.measure(2.0);
    let (w, h) = (c.w, c.h);
    c.flood(|x, y| {
        let puff = hills(x * 0.055 - t * 0.05, y * 0.1) * 0.65 + hills(x * 0.15 - t * 0.08, y * 0.22) * 0.35;
        (WHITE, ramp(0.5, 0.78, puff) * 0.85)
    });
    let count = crowd(c, 1000.0, 3, 9);
    for n in 0..count {
        let k = n as f32;
        let size = 2.9 + roll(n, 1) * 2.0;
        // each has its own piece of sky, and pulls about in it
        let x = w * ((k * 0.618 + 0.13).fract() * 0.9 + 0.05) + (t * 0.42 + k * 2.0).sin() * 5.0 + (t * 1.3 + k).sin();
        let y = h * (0.12 + (k * 0.377).fract() * 0.62) + (t * 0.55 + k * 1.3).cos() * 3.0;
        let lean = (t * 0.42 + k * 2.0).cos() * 0.4 + (t * 1.9 + k).sin() * 0.1;
        let (sin, cos) = lean.sin_cos();
        let turn = |(dx, dy): (f32, f32)| (x + dx * cos - dy * sin, y + dx * sin + dy * cos);
        let roof = (w * (0.2 + 0.6 * roll(n, 2)), h + 4.0);
        let from = turn((0.0, size * 0.2));
        c.trace((0..=24).map(|i| {
            let q = i as f32 / 24.0;
            (from.0 + (roof.0 - from.0) * q, from.1 + (roof.1 - from.1) * q + (q * PI).sin() * 5.0)
        }), s.dim, 0.42);
        let (one, two) = (s.paints[n % 4], s.paints[(n + 1 + n / 4) % 4]);
        c.patch(x - size * 1.5, y - size * 1.6, x + size * 1.5, y + size * 1.6, |px, py| {
            let (dx, dy) = (px - x, py - y);
            let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
            let edge = size * 1.25 - u.abs() - v.abs();
            let tone = if (u > 0.0) == (v > 0.0) { one } else { two };
            (if n % 3 == 0 { if v < 0.0 { one } else { two } } else { tone }, ramp(-0.4, 0.5, edge))
        });
        let tail = turn((0.0, size * 1.25));
        c.trace((0..=10).map(|i| {
            let q = i as f32;
            (tail.0 - sin * q * 0.7 + (t * 3.2 - q * 0.7 + k).sin() * q * 0.14, tail.1 + q * 0.7)
        }), one, 0.95);
    }
}

// ---- marigold --------------------------------------------------------------

fn marigold(c: &mut Canvas, t: f32, s: &Skin) {
    c.measure(2.0);
    let [orange, yellow, green, deep] = s.paints;
    let (w, h) = (c.w, c.h);
    let flower = |c: &mut Canvas, at: (f32, f32), r: f32, n: usize| {
        let base = if n % 2 == 0 { orange } else { yellow };
        c.patch(at.0 - r - 1.0, at.1 - r - 1.0, at.0 + r + 1.0, at.1 + r + 1.0, |x, y| {
            let (dx, dy) = (x - at.0, y - at.1);
            let d = dx.hypot(dy) / r;
            let frill = (dy.atan2(dx) * 7.0 + d * 5.0 + n as f32).sin();
            (base.to(deep, ramp(0.6, 0.0, d) * 0.5 + frill * 0.12).to(WHITE, ramp(-0.2, -1.0, dy / r) * 0.16), ramp(1.12, 0.82, d + frill * 0.06))
        });
    };
    // a swag along the lintel
    let bay = 26.0;
    for i in 0..(w / bay) as usize + 1 {
        for j in 0..9 {
            let k = j as f32 / 9.0;
            let y = 0.4 + (k * PI).sin() * (4.2 + sway(t, i as f32 * bay) * 0.4);
            flower(c, ((i as f32 + k) * bay, y), 1.7, i + j);
        }
    }
    // and strings hanging from it, each swinging on its own
    let gap = 13.0;
    for i in 0..(w / gap) as usize + 1 {
        let x = i as f32 * gap;
        let edge = ((x / w - 0.5).abs() * 2.0).min(1.0);
        let long = h * (0.16 + edge.powi(2) * 0.5 + roll(i, 1) * 0.08);
        let step = 3.1;
        let swing = |y: f32| x + (t * 0.8 + i as f32 * 0.9).sin() * (y / h).powf(1.3) * 7.0;
        c.trace((0..=(long as usize)).map(|y| (swing(y as f32), y as f32)), green, 0.6);
        let count = (long / step) as usize;
        for j in 0..count {
            let y = j as f32 * step + 1.4;
            flower(c, (swing(y), y), 1.75, i + j / 2);
        }
        let end = (swing(long), count as f32 * step + 1.2);
        for side in [-1.0, 0.0, 1.0] {
            c.blob((end.0 + side * 1.1, end.1 + 1.1), (0.6, 1.5), side * -0.5, green, 0.92);
        }
    }
    for n in 0..crowd(c, 420.0, 3, 20) {
        let fall = t * (0.03 + roll(n, 2) * 0.03) + roll(n, 3);
        let y = fall.fract() * (h + 4.0) - 2.0;
        let x = roll(n + fall as usize * 5, 4) * w + (t * 1.2 + n as f32).sin() * 2.0;
        c.blob((x, y), (0.95, 0.5), t + n as f32, if n % 2 == 0 { orange } else { yellow }, 0.85);
    }
}
