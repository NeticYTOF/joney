//! The canvas the scenery is painted on, and how a painting becomes characters.
//!
//! It is a picture: eight dots to a cell, two across and four down, each any colour at all,
//! with soft edges. A cell of a terminal can only show two colours at once, so each cell is
//! given the two that say most about its eight dots and the block character that shares
//! them out. A colour that is the paper is left to the terminal.

use std::f32::consts::TAU;

pub(super) type Rgb = [f32; 3];
pub(super) type Point = (f32, f32);

/// a colour written the way the looks write them
pub(super) const fn rgb(hex: u32) -> Rgb {
    [
        ((hex >> 16) & 255) as f32 / 255.0,
        ((hex >> 8) & 255) as f32 / 255.0,
        (hex & 255) as f32 / 255.0,
    ]
}

pub(super) fn mix(a: Rgb, b: Rgb, share: f32) -> Rgb {
    let share = share.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share, a[2] + (b[2] - a[2]) * share]
}

/// nought before one edge, one after the other, and smooth between
pub(super) fn smooth(from: f32, to: f32, at: f32) -> f32 {
    let t = ((at - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// a number between nought and one that is always the same for the same two
pub(super) fn chance(a: usize, b: usize) -> f32 {
    let mut x = (a as u32).wrapping_mul(0x9e37_79b9) ^ (b as u32).wrapping_mul(0x85eb_ca6b);
    x = (x ^ (x >> 16)).wrapping_mul(0x45d9_f3b5);
    x = (x ^ (x >> 16)).wrapping_mul(0x45d9_f3b5);
    ((x ^ (x >> 16)) & 0xffff) as f32 / 65535.0
}

/// smooth noise, nought to one, about one hill to a unit
pub(super) fn noise(x: f32, y: f32) -> f32 {
    let (cx, cy) = (x.floor(), y.floor());
    let (fx, fy) = (x - cx, y - cy);
    let (fx, fy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let at = |dx: i32, dy: i32| chance((cx as i32 + dx + 4096) as usize, (cy as i32 + dy + 4096) as usize);
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * fx;
    let low = at(0, 1) + (at(1, 1) - at(0, 1)) * fx;
    top + (low - top) * fy
}

/// noise with finer noise on it
pub(super) fn cloud(x: f32, y: f32) -> f32 {
    noise(x, y) * 0.57 + noise(x * 2.1 + 9.2, y * 2.1 + 3.7) * 0.29 + noise(x * 4.3 + 1.7, y * 4.3 + 8.1) * 0.14
}

/// go over a long list in pieces of so many whole rows, on every hand there is when it is
/// long enough to be worth handing out
pub(super) fn share<T: Send>(list: &mut [T], row: usize, worth: usize, work: impl Fn(usize, &mut [T]) + Sync) {
    if list.len() < worth {
        work(0, list);
        return;
    }
    let hands = std::thread::available_parallelism().map_or(1, |n| n.get().min(12));
    let piece = (list.len() / row).div_ceil(hands).max(1) * row;
    std::thread::scope(|scope| {
        for (at, part) in list.chunks_mut(piece).enumerate() {
            let work = &work;
            scope.spawn(move || work(at * piece, part));
        }
    });
}

pub(super) struct Canvas {
    pub w: f32,
    pub h: f32,
    pub paper: Rgb,
    dots: Vec<Rgb>,
    /// what may be painted on just now, from one corner to the other
    within: (i32, i32, i32, i32),
    /// how much of the painting shows at each dot: none beside a word, all of it well away
    veil: Vec<f32>,
}

impl Canvas {
    /// `open` is how clear of words each cell is, nought to one
    pub fn new(cells: (usize, usize), paper: Rgb, open: &[f32]) -> Self {
        let (columns, rows) = cells;
        let (w, h) = (columns * 2, rows * 4);
        let mut veil = vec![0.0; w * h];
        share(&mut veil, w, 40_000, |first, veil| {
            for (line, veil) in veil.chunks_mut(w).enumerate() {
                let y = first / w + line;
                // the middles of the cells either side of this dot
                let down = (y as f32 + 0.5) / 4.0 - 0.5;
                let (above, fy) = (down.floor(), down - down.floor());
                let above_row = above.max(0.0) as usize;
                let below_row = ((above + 1.0) as usize).min(rows - 1);
                for (x, veil) in veil.iter_mut().enumerate() {
                    if open[y / 4 * columns + x / 2] <= 0.0 {
                        continue;
                    }
                    let along = (x as f32 + 0.5) / 2.0 - 0.5;
                    let (left, fx) = (along.floor(), along - along.floor());
                    let (l, r) = (left.max(0.0) as usize, ((left + 1.0) as usize).min(columns - 1));
                    let row = |row: usize| open[row * columns + l] * (1.0 - fx) + open[row * columns + r] * fx;
                    *veil = row(above_row) * (1.0 - fy) + row(below_row) * fy;
                }
            }
        });
        Self { w: w as f32, h: h as f32, paper, dots: vec![paper; w * h], within: (0, 0, w as i32, h as i32), veil }
    }

    /// how clear of words a stretch of it is, nought to one
    pub fn clear(&self, from: Point, to: Point) -> f32 {
        let (mut sum, mut count) = (0.0, 0.0f32);
        for y in (from.1.max(0.0) as usize..to.1.clamp(0.0, self.h) as usize).step_by(4) {
            for x in (from.0.max(0.0) as usize..to.0.clamp(0.0, self.w) as usize).step_by(4) {
                sum += self.veil[y * self.w as usize + x];
                count += 1.0;
            }
        }
        sum / count.max(1.0)
    }

    /// the whole picture at once, from somebody who painted it elsewhere
    pub fn put(&mut self, dots: impl Iterator<Item = Rgb>) {
        for (dot, new) in self.dots.iter_mut().zip(dots) {
            *dot = new;
        }
    }

    /// lay a colour over one dot
    pub fn dot(&mut self, x: i32, y: i32, color: Rgb, much: f32) {
        let (x0, y0, x1, y1) = self.within;
        if x < x0 || y < y0 || x >= x1 || y >= y1 || much <= 0.003 {
            return;
        }
        let at = y as usize * self.w as usize + x as usize;
        if self.veil[at] > 0.0 {
            self.dots[at] = mix(self.dots[at], color, much);
        }
    }

    /// paint every dot of a rectangle with whatever `ink` says is there: a colour, and how much
    pub fn shape(&mut self, from: Point, to: Point, ink: impl Fn(f32, f32) -> (Rgb, f32)) {
        let within = self.within;
        let (x0, y0) = ((from.0.floor() as i32).max(within.0), (from.1.floor() as i32).max(within.1));
        let (x1, y1) = ((to.0.ceil() as i32).min(within.2), (to.1.ceil() as i32).min(within.3));
        for y in y0..y1 {
            for x in x0..x1 {
                if self.veil[y as usize * self.w as usize + x as usize] > 0.0 {
                    let (color, much) = ink(x as f32 + 0.5, y as f32 + 0.5);
                    self.dot(x, y, color, much);
                }
            }
        }
    }

    /// paint the whole canvas the same way, on as many threads as it is worth
    pub fn wash(&mut self, ink: impl Fn(f32, f32) -> (Rgb, f32) + Sync) {
        self.wash_below(0.0, ink);
    }

    /// the same for what never comes up past some height, which leaves the rest alone
    pub fn wash_below(&mut self, top: f32, ink: impl Fn(f32, f32) -> (Rgb, f32) + Sync) {
        let (w, veil) = (self.w as usize, &self.veil);
        let skip = top.clamp(0.0, self.h) as usize * w;
        share(&mut self.dots[skip..], w, 40_000, |first, dots| {
            for (at, dot) in dots.iter_mut().enumerate() {
                let at = skip + first + at;
                if veil[at] > 0.0 {
                    let (color, much) = ink((at % w) as f32 + 0.5, (at / w) as f32 + 0.5);
                    if much > 0.003 {
                        *dot = mix(*dot, color, much);
                    }
                }
            }
        });
    }

    /// work something out for every dot, on every hand there is, for a scene to keep
    pub fn once(&self, of: impl Fn(f32, f32) -> [f32; 4] + Sync) -> Vec<[f32; 4]> {
        let (w, h) = (self.w as usize, self.h as usize);
        let mut out = vec![[0.0; 4]; w * h];
        share(&mut out, w, 0, |first, dots| {
            for (at, dot) in dots.iter_mut().enumerate() {
                *dot = of(((first + at) % w) as f32, ((first + at) / w) as f32);
            }
        });
        out
    }

    /// paint nothing further down than this until `whole` is given back what this says
    pub fn under(&mut self, y: f32) -> (i32, i32, i32, i32) {
        let all = self.within;
        self.within.3 = all.3.min(y.round() as i32);
        all
    }

    pub fn whole(&mut self, all: (i32, i32, i32, i32)) {
        self.within = all;
    }

    /// paint several things as one, and lay that down as thinly as asked, so that what is
    /// behind a fish does not show through it while it comes and goes
    pub fn group(&mut self, from: Point, to: Point, much: f32, paint: impl FnOnce(&mut Self)) {
        if much <= 0.003 {
            return;
        }
        let (x0, y0) = (from.0.max(0.0) as usize, from.1.max(0.0) as usize);
        let (x1, y1) = (to.0.clamp(0.0, self.w) as usize, to.1.clamp(0.0, self.h) as usize);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // nothing sticks out of its own place, where it would not come and go with the rest
        let all = self.within;
        self.within =
            (all.0.max(x0 as i32), all.1.max(y0 as i32), all.2.min(x1 as i32), all.3.min(y1 as i32));
        if much >= 0.997 {
            paint(self);
            self.within = all;
            return;
        }
        let w = self.w as usize;
        let was: Vec<Rgb> = (y0..y1).flat_map(|y| self.dots[y * w + x0..y * w + x1].to_vec()).collect();
        paint(self);
        self.within = all;
        for (y, was) in (y0..y1).zip(was.chunks(x1 - x0)) {
            for (dot, was) in self.dots[y * w + x0..y * w + x1].iter_mut().zip(was) {
                *dot = mix(*was, *dot, much);
            }
        }
    }

    /// paint something whose foot thins out, from one height down to another, to what was there
    /// before it, as if it stood in mist
    pub fn mist(&mut self, from: f32, to: f32, paint: impl FnOnce(&mut Self)) {
        let w = self.w as usize;
        let rows = from.max(0.0) as usize..to.clamp(0.0, self.h) as usize;
        let was = self.dots[(rows.start * w).min(rows.end * w)..rows.end * w].to_vec();
        paint(self);
        let (x0, x1) = (self.within.0.max(0) as usize, self.within.2.max(0) as usize);
        for (y, was) in rows.zip(was.chunks(w)) {
            let much = smooth(from, to, y as f32 + 1.0);
            for x in x0..x1.min(w) {
                let dot = &mut self.dots[y * w + x];
                *dot = mix(*dot, was[x], much);
            }
        }
    }

    pub fn disc(&mut self, at: Point, r: f32, color: Rgb, much: f32) {
        self.oval(at, r, r, 0.0, color, much);
    }

    /// an ellipse, turned by an angle
    pub fn oval(&mut self, at: Point, rx: f32, ry: f32, turn: f32, color: Rgb, much: f32) {
        let far = rx.max(ry) + 1.0;
        let (sin, cos) = turn.sin_cos();
        let least = rx.min(ry).max(0.3);
        self.shape((at.0 - far, at.1 - far), (at.0 + far, at.1 + far), |x, y| {
            let (dx, dy) = (x - at.0, y - at.1);
            let (u, v) = ((dx * cos + dy * sin) / rx, (dy * cos - dx * sin) / ry);
            (color, much * ((1.0 - u.hypot(v)) * least + 0.5).clamp(0.0, 1.0))
        });
    }

    /// light that falls away from a point
    pub fn glow(&mut self, at: Point, r: f32, color: Rgb, much: f32) {
        self.shape((at.0 - r, at.1 - r), (at.0 + r, at.1 + r), |x, y| {
            let far = ((x - at.0).hypot(y - at.1) / r).min(1.0);
            (color, much * (1.0 - far) * (1.0 - far))
        });
    }

    /// a line that goes from one width to another, round at the ends
    pub fn stroke(&mut self, from: Point, to: Point, wide: (f32, f32), color: Rgb, much: f32) {
        let far = wide.0.max(wide.1) / 2.0 + 1.0;
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let long = (dx * dx + dy * dy).max(0.0001);
        self.shape(
            (from.0.min(to.0) - far, from.1.min(to.1) - far),
            (from.0.max(to.0) + far, from.1.max(to.1) + far),
            |x, y| {
                let t = (((x - from.0) * dx + (y - from.1) * dy) / long).clamp(0.0, 1.0);
                let off = (x - from.0 - dx * t).hypot(y - from.1 - dy * t);
                (color, much * ((wide.0 + (wide.1 - wide.0) * t) / 2.0 - off + 0.5).clamp(0.0, 1.0))
            },
        );
    }

    /// a ring seen at a slant
    pub fn ring(&mut self, at: Point, rx: f32, ry: f32, wide: f32, color: Rgb, much: f32) {
        let far = wide + 1.0;
        self.shape((at.0 - rx - far, at.1 - ry - far), (at.0 + rx + far, at.1 + ry + far), |x, y| {
            let (dx, dy) = (x - at.0, y - at.1);
            let round = (dx / rx).hypot(dy / ry).max(0.0001);
            // how far off the line a dot is, measured along the way out to it
            let off = (dx.hypot(dy) * (1.0 - 1.0 / round)).abs();
            (color, much * (wide / 2.0 - off + 0.5).clamp(0.0, 1.0))
        });
    }

    /// a leaf or a petal: widest part way along, pointed at the tip, one colour going to
    /// another on the way there
    pub fn leaf(&mut self, from: Point, to: Point, wide: f32, belly: f32, colors: (Rgb, Rgb), much: f32) {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let long = dx.hypot(dy).max(0.01);
        let (ux, uy) = (dx / long, dy / long);
        let far = wide / 2.0 + 1.0;
        self.shape(
            (from.0.min(to.0) - far, from.1.min(to.1) - far),
            (from.0.max(to.0) + far, from.1.max(to.1) + far),
            |x, y| {
                let (px, py) = (x - from.0, y - from.1);
                let along = (px * ux + py * uy) / long;
                if !(-0.05..=1.05).contains(&along) {
                    return (colors.0, 0.0);
                }
                let t = along.clamp(0.0, 1.0);
                let shape = if t < belly {
                    (t / belly * TAU / 4.0).sin()
                } else {
                    ((t - belly) / (1.0 - belly) * TAU / 4.0).cos()
                };
                let off = (py * ux - px * uy).abs();
                (mix(colors.0, colors.1, t), much * (shape * wide / 2.0 - off + 0.4).clamp(0.0, 1.0))
            },
        );
    }

    /// what one cell looks like: the character, and the two colours. `None` for a colour is
    /// the paper showing through, and nothing at all is a cell with nothing painted on it
    pub fn cell(&self, column: usize, row: usize, coarse: bool, shown: f32) -> Option<Cell> {
        let w = self.w as usize;
        let mut dots = [self.paper; 8];
        for (at, dot) in dots.iter_mut().enumerate() {
            let from = (row * 4 + at / 2) * w + column * 2 + at % 2;
            *dot = mix(self.paper, self.dots[from], self.veil[from] * shown);
        }
        if coarse {
            // the older quarter blocks are the same thing with half as many rows
            for at in [0, 1, 4, 5] {
                let both = mix(dots[at], dots[at + 2], 0.5);
                dots[at] = both;
                dots[at + 2] = both;
            }
        }
        // start from the two dots that differ most, and let each dot join the nearer
        let apart = |a: Rgb, b: Rgb| {
            let (r, g, b) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
            r * r * 0.9 + g * g * 1.5 + b * b * 0.6
        };
        let furthest = |from: Rgb| (0..8).max_by(|a, b| apart(dots[*a], from).total_cmp(&apart(dots[*b], from))).unwrap_or(0);
        let one = furthest(self.paper);
        if apart(dots[one], self.paper) < 0.0002 {
            return None;
        }
        let (mut ink, mut ground) = (dots[one], dots[furthest(dots[one])]);
        let mut bits = 0u8;
        for _ in 0..2 {
            bits = 0;
            let mut sums = [([0.0f32; 3], 0.0f32); 2];
            for (at, dot) in dots.iter().enumerate() {
                let side = usize::from(apart(*dot, ink) < apart(*dot, ground));
                bits |= (side as u8) << at;
                for (sum, part) in sums[side].0.iter_mut().zip(dot) {
                    *sum += part;
                }
                sums[side].1 += 1.0;
            }
            let mean = |(sum, count): ([f32; 3], f32), was: Rgb| {
                if count > 0.0 { sum.map(|part| part / count) } else { was }
            };
            ink = mean(sums[1], ink);
            ground = mean(sums[0], ground);
        }
        if bits == 0 || apart(ink, ground) < 0.00025 {
            // one flat colour is a filled cell with nothing written in it
            let flat = mix(ground, ink, bits.count_ones() as f32 / 8.0);
            return Some(Cell { bits: 0, ink: bytes(flat), ground: Some(bytes(flat)) });
        }
        // the terminal shows its own paper wherever the painting is only that
        if apart(ink, self.paper) < 0.00025 {
            (ink, ground, bits) = (ground, ink, !bits);
        }
        let bare = apart(ground, self.paper) < 0.00025;
        Some(Cell { bits, ink: bytes(ink), ground: (!bare).then(|| bytes(ground)) })
    }
}

/// a cell of the painting
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Cell {
    pub bits: u8,
    pub ink: [u8; 3],
    pub ground: Option<[u8; 3]>,
}

impl Cell {
    /// whether nobody could tell these two apart, so the terminal need not be told
    pub fn like(&self, other: &Self) -> bool {
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3);
        self.bits == other.bits
            && near(self.ink, other.ink)
            && match (self.ground, other.ground) {
                (Some(a), Some(b)) => near(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

fn bytes(color: Rgb) -> [u8; 3] {
    color.map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// the character that fills these eight blocks of a cell
pub(super) fn block(bits: u8) -> char {
    // sixteen patterns are the older quarter blocks, counted as top left, top right,
    // bottom left and bottom right
    const QUARTERS: [char; 16] = [
        ' ', '\u{2598}', '\u{259d}', '\u{2580}', '\u{2596}', '\u{258c}', '\u{259e}', '\u{259b}',
        '\u{2597}', '\u{259a}', '\u{2590}', '\u{259c}', '\u{2584}', '\u{2599}', '\u{259f}', '\u{2588}',
    ];
    const MASKS: [u8; 4] = [0x05, 0x0a, 0x50, 0xa0];
    // and ten more are characters of their own, outside the run of octants
    const ODD: [(u8, char); 10] = [
        (0x01, '\u{1cea8}'),
        (0x02, '\u{1ceab}'),
        (0x03, '\u{1fb82}'),
        (0x14, '\u{1fbe6}'),
        (0x28, '\u{1fbe7}'),
        (0x3f, '\u{1fb85}'),
        (0x40, '\u{1cea3}'),
        (0x80, '\u{1cea0}'),
        (0xc0, '\u{2582}'),
        (0xfc, '\u{2586}'),
    ];
    let quarters = |n: usize| (0..4).filter(|at| n & (1 << at) != 0).fold(0u8, |all, at| all | MASKS[at]);
    if let Some(n) = (0..16).find(|n| quarters(*n) == bits) {
        return QUARTERS[n];
    }
    if let Some((_, glyph)) = ODD.iter().find(|(known, _)| *known == bits) {
        return *glyph;
    }
    let skipped = (0..16).filter(|n| quarters(*n) < bits).count() + ODD.iter().filter(|(known, _)| *known < bits).count();
    char::from_u32(0x1cd00 + u32::from(bits) - skipped as u32).unwrap_or(' ')
}
