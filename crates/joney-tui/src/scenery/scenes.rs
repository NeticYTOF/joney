//! The scenes themselves, one to a look.
//!
//! Each is a function of the time and of where there is room. Sizes are in dots, which are
//! square: two to a column and four to a row.

use std::f32::consts::{PI, TAU};

use super::canvas::{Canvas, Point, Rgb, chance, cloud, mix, noise, rgb, smooth};
use super::{Home, Patch, Room, World, zoom};
use crate::looks::Scene;

const WHITE: Rgb = [1.0, 1.0, 1.0];

/// how much room each scene's inhabitants want
pub(super) fn room(scene: Scene, zoom: f32) -> Room {
    let (least, most, count) = match scene {
        Scene::Garden => ((10, 5), (56, 15), 5),
        Scene::Petals => ((24, 8), (66, 18), 1),
        Scene::Bamboo => ((10, 9), (34, 20), 6),
        Scene::Hills => ((14, 5), (38, 11), 4),
        Scene::Pond => ((14, 6), (46, 12), 7),
        Scene::Ocean => ((12, 5), (26, 10), 1),
        Scene::Glow => ((9, 7), (22, 16), 6),
        Scene::Veins | Scene::Seigaiha | Scene::Rainfall | Scene::Curtains | Scene::Cracks | Scene::Mango => ((1, 1), (1, 1), 0),
        Scene::Ember | Scene::Doodle | Scene::Indigo | Scene::Firefly | Scene::Chai | Scene::Jali | Scene::Kites | Scene::Marigold => ((1, 1), (1, 1), 0),
    };
    // the sky of the two that have a sky
    let down = match scene {
        Scene::Hills => 0.74,
        Scene::Ocean => 0.66,
        _ => 1.0,
    };
    let most = ((most.0 as f32 * zoom) as usize, (most.1 as f32 * zoom) as usize);
    Room { least, most, count, down }
}

pub(super) fn paint(c: &mut Canvas, world: &mut World, scene: Scene, t: f32) {
    let zoom = zoom((c.w as usize / 2, c.h as usize / 4));
    let homes = std::mem::take(&mut world.homes);
    match scene {
        Scene::Garden => {
            drift(c, t, &POLLEN, zoom);
            each(c, &homes, |c, home| garden(c, home, t, zoom));
        }
        Scene::Veins => inlay(c, &mut world.still, t, &DAY),
        Scene::Seigaiha => seigaiha(c, t, zoom),
        Scene::Petals => {
            valley(c, t, zoom);
            each(c, &homes, |c, home| bough(c, home, t, zoom));
            drift(c, t, &BLOSSOM, zoom);
        }
        Scene::Bamboo => {
            misty(c, t, zoom);
            drift(c, t, &LEAVES, zoom);
            each(c, &homes, |c, home| {
                let foot = home.patch.y + home.patch.h;
                if foot < c.h - 6.0 {
                    // a stand with a line of words under it has no ground to be in
                    let from = foot - (home.patch.h * 0.4).min(20.0 * zoom);
                    c.mist(from, foot, |c| grove(c, home, t, zoom));
                } else {
                    grove(c, home, t, zoom);
                }
            });
        }
        Scene::Hills => {
            // the first home is the sun's, and it goes down behind the hills
            each(c, &homes, |c, home| sky(c, home, t, zoom));
            hills(c, t, zoom);
        }
        Scene::Pond => {
            shimmer(c, t);
            each(c, &homes, |c, home| pond(c, home, t, zoom));
        }
        Scene::Ocean => {
            stars(c, t, 0.62, rgb(0xcfe0ff));
            each(c, &homes, |c, home| moon(c, home, t, zoom));
            let moon = homes.first().map(|home| (home.patch.x + home.patch.w / 2.0, smooth(0.0, 1.0, home.here)));
            ocean(c, t, zoom, moon);
        }
        Scene::Rainfall => rain(c, t, zoom),
        Scene::Curtains => aurora(c, t, zoom),
        Scene::Glow => {
            deep(c, t);
            each(c, &homes, |c, home| jelly(c, home, t, zoom));
        }
        Scene::Cracks => cracks(c, &mut world.still, t),
        Scene::Mango => mango(c, &mut world.still, world.page, t, zoom),
        Scene::Ember | Scene::Doodle | Scene::Indigo | Scene::Firefly | Scene::Chai | Scene::Jali | Scene::Kites | Scene::Marigold => super::own::paint(c, scene, t),
    }
    world.homes = homes;
}

fn each(c: &mut Canvas, homes: &[Home], paint: impl Fn(&mut Canvas, &Home)) {
    for home in homes {
        let p = home.patch;
        let much = smooth(0.0, 1.0, home.here);
        c.group((p.x, p.y), (p.x + p.w, p.y + p.h), much, |c| paint(c, home));
    }
}

/// a wind that comes in gusts and crosses the window from one side to the other
fn wind(t: f32, x: f32) -> f32 {
    let gust = noise(t * 0.35 - x * 0.006, 3.0);
    (t * 1.5 - x * 0.05).sin() * (0.35 + gust) + (gust - 0.4) * 1.2
}

/// how many times something as long as `life` has come round, and how far this time is
fn round(t: f32, life: f32, lag: f32) -> (usize, f32) {
    let at = t / life + lag;
    (at.floor() as usize, at.fract())
}

/// a flower seen from the front: petals that go from one colour at the heart to another at
/// the tip, a darker one behind each gap
fn flower(c: &mut Canvas, at: Point, r: f32, turn: f32, count: usize, colors: (Rgb, Rgb), heart: Rgb) {
    let wide = r * (4.4 / count as f32).min(1.0);
    for (behind, colors) in [(0.5, (mix(colors.0, heart, 0.3), mix(colors.1, colors.0, 0.75))), (0.0, colors)] {
        for petal in 0..count {
            let a = (petal as f32 + behind) / count as f32 * TAU + turn;
            let reach = r * if behind > 0.0 { 0.86 } else { 1.0 };
            c.leaf(at, (at.0 + a.cos() * reach, at.1 + a.sin() * reach), wide, 0.66, colors, 1.0);
        }
    }
    c.disc(at, (r * 0.27).max(0.9), heart, 1.0);
    c.disc((at.0 - r * 0.06, at.1 - r * 0.08), r * 0.13, mix(heart, WHITE, 0.45), 1.0);
}

// ---- creme ----

fn butterfly(c: &mut Canvas, at: Point, t: f32, seed: usize, lean: f32, big: f32) {
    let wings = [(0xe4572e, 0xf7b538), (0x2f6db5, 0x86c5e8), (0xc9447c, 0xf6a6b8), (0x1f8a80, 0x9bdcc0)][seed % 4];
    let (edge, inner) = (rgb(wings.0), rgb(wings.1));
    let open = 0.3 + 0.7 * (t * 7.5 + seed as f32).sin().abs();
    for side in [-1.0, 1.0] {
        let to = |out: f32, up: f32| (at.0 + (side * out * open + lean * up * 0.2) * big, at.1 - up * big);
        c.leaf(at, to(7.0, 5.5), 5.6 * big, 0.66, (inner, edge), 1.0);
        c.leaf(at, to(5.2, -4.4), 4.4 * big, 0.62, (inner, mix(edge, inner, 0.25)), 1.0);
        c.disc(to(4.8, 3.9), 0.8 * big, mix(inner, WHITE, 0.6), open);
    }
    let dark = rgb(0x3b2f2a);
    c.stroke((at.0 + lean * 0.5, at.1 - 2.6 * big), (at.0 - lean * 0.5, at.1 + 3.0 * big), (1.3 * big, 0.9 * big), dark, 1.0);
}

fn garden(c: &mut Canvas, home: &Home, t: f32, zoom: f32) {
    let Patch { x, y, w, h } = home.patch;
    let foot = y + h;
    // a bigger bed has bigger flowers in it rather than more
    let big = (h / 34.0).clamp(1.0, 1.55 * zoom);
    let (stem, leaf) = (rgb(0x3f8f6b), rgb(0x86bf74));
    // grass, the back of it paler
    for blade in 0..(w / 2.6) as usize {
        let seed = home.seed * 97 + blade;
        let bx = x + 2.0 + blade as f32 * 2.6 + chance(seed, 1) * 1.6;
        let tall = 3.0 + chance(seed, 2) * 5.5;
        let tip = (bx + (chance(seed, 3) - 0.5) * 3.0 + wind(t, bx) * tall * 0.16, foot - tall);
        c.stroke((bx, foot), tip, (1.3, 0.4), mix(leaf, stem, chance(seed, 4)), 0.4 + chance(seed, 5) * 0.4);
    }
    let kinds = [(0xf08a5d, 0xe2492d), (0xf9cf63, 0xf0a019), (0xf4a3bd, 0xd2497e), (0x8fb8e6, 0x3a6cb6), (0xb9a2e0, 0x7a55b5)];
    // the flowers leave the air over them to the butterfly, where there is one
    let flown = h >= 34.0 && w >= 34.0 && home.slot % 3 != 2;
    let air = if flown { 14.0 * zoom } else { 0.0 };
    let beds = ((w - 12.0) / (15.0 * big)).max(1.0) as usize;
    for i in 0..beds {
        let seed = home.seed * 31 + i;
        let bx = x + 7.5 + (i as f32 + 0.5) * (w - 15.0) / beds as f32 + (chance(seed, 6) - 0.5) * 4.0;
        let tall = (h - 7.0 * big - air).min((13.0 + chance(seed, 7) * 14.0) * big);
        let sway = wind(t, bx) * tall * 0.075;
        let middle = (bx + sway * 0.3, foot - tall * 0.55);
        let head = (bx + sway, foot - tall);
        c.stroke((bx, foot), middle, (1.7 * big, 1.4 * big), stem, 1.0);
        c.stroke(middle, head, (1.4 * big, 1.1 * big), stem, 1.0);
        for (side, up) in [(1.0, 0.24), (-1.0, 0.4)] {
            let from = (bx + sway * up * 0.5, foot - tall * up);
            let droop = wind(t + 0.3, bx) * 0.6;
            c.leaf(from, (from.0 + side * 6.5 * big + droop, from.1 - 3.6 * big - droop), 2.9 * big, 0.45, (stem, leaf), 1.0);
        }
        let (inner, outer) = kinds[(home.seed * 2 + i * 3 + i / 5) % 5];
        let colors = (rgb(inner), rgb(outer));
        let grown = (5.0 + chance(seed, 8) * 1.3) * big;
        if seed % 3 == 1 {
            // a tulip: two outer petals folded round a paler one
            let tilt = sway * 0.4;
            for (lean, colors) in [(0.0, (colors.1, colors.0)), (-2.6, colors), (2.6, colors)] {
                let lean = lean * big;
                c.leaf((head.0 + lean * 0.35, head.1 + 3.2 * big), (head.0 + lean + tilt, head.1 - 4.8 * big), 4.6 * big, 0.42, colors, 1.0);
            }
        } else {
            let heart = if outer == 0xf0a019 { rgb(0x8a4b1c) } else { rgb(0xf5b83a) };
            flower(c, head, grown, sway * 0.12 + seed as f32, [5, 8][seed % 2], colors, heart);
        }
    }
    if flown {
        let lag = home.slot as f32 * 2.1;
        let at = (
            x + w / 2.0 + ((t * 0.31 + lag).sin() * 0.72 + (t * 0.83 + lag).sin() * 0.28) * (w / 2.0 - 9.0 * zoom),
            y + 8.0 * zoom + ((t * 0.9 + lag).sin() * 0.5 + 0.5) * (h * 0.06) + (t * 7.5 + lag).cos() * 0.5,
        );
        butterfly(c, at, t, home.seed, (t * 0.31 + lag).cos(), zoom);
    }
}

// ---- marble ----

/// where a dot of the slab is: how far from the nearest vein, how wide the gold there is,
/// how much smoke there is in the stone, and how strong the vein is
fn slab(x: f32, y: f32, fine: bool) -> [f32; 4] {
    // the stone was folded while it was soft, in big slow folds with small ones on them
    let fold = |s: f32, k: f32| noise(x * s + k, y * s * 1.3 + k * 2.0) - 0.5;
    let (px, py) = (x + fold(0.017, 3.0) * 62.0 + fold(0.06, 11.0) * 13.0, y + fold(0.017, 40.0) * 48.0 + fold(0.06, 27.0) * 11.0);
    // and its grain runs down from left to right
    let (sin, cos) = 0.42f32.sin_cos();
    let (u, v) = (px * cos + py * sin, py * cos - px * sin);
    let (off, half, much) = if fine { threads(u, v) } else { seams(u, v) };
    // the smoke lies along one side of a vein and drifts off it
    let drift = cloud(u * 0.012 + 7.0, v * 0.03 + 2.0);
    let smoke = smooth(26.0, 0.0, off) * smooth(0.35, 0.75, drift) * 0.2 + (drift - 0.5).max(0.0) * 0.28;
    [off, half, smoke, much]
}

/// gold as fine as thread: each vein swells, thins to a hair and gives out
fn threads(u: f32, v: f32) -> (f32, f32, f32) {
    let (off, pair) = shards(u, v, (190.0, 52.0), 0.34);
    let press = noise(u * 0.022 + pair * 50.0, pair * 9.0);
    let half = smooth(0.22, 0.85, press) * (0.5 + pair * pair * 1.5);
    let (hair, one) = shards(u * 1.1 + 400.0, v * 1.1 + 90.0, (92.0, 25.0), 0.62);
    let hair_half = smooth(0.42, 0.9, noise(u * 0.04 + one * 30.0, 3.0)) * 0.36;
    let (off, half) = if hair - hair_half < off - half { (hair, hair_half) } else { (off, half) };
    (off, half, if half < 0.04 { 0.0 } else { 1.0 })
}

/// gold poured into a break: it swells and thins but is never less than a whole line
fn seams(u: f32, v: f32) -> (f32, f32, f32) {
    let (off, pair) = shards(u, v, (170.0, 50.0), 0.22);
    let half = 0.62 + noise(u * 0.03 + pair * 50.0, pair * 9.0).powi(2) * (0.5 + pair * 1.5);
    // and finer, paler ones wander between them, going out as softly as they came in
    let (hair, one) = shards(u + 400.0, v + 90.0, (120.0, 33.0), 0.5);
    let faint = smooth(0.35, 0.7, noise(u * 0.022 + one * 30.0, 3.0)) * 0.55;
    if off - half > hair - 0.5 { (hair, 0.5, faint) } else { (off, half, 1.0) }
}

/// what a slab is made of, and which part of the stone it was cut from
struct Stone {
    cut: Point,
    /// whether the gold in it is thread, or poured
    fine: bool,
    smoke: Rgb,
    /// the gold at its edge, along its middle, and where light is on it
    gold: [Rgb; 3],
}

const DAY: Stone = Stone { cut: (0.0, 0.0), fine: true, smoke: rgb(0x8d8f99), gold: [rgb(0xa87416), rgb(0xd9a02a), rgb(0xffeaa8)] };
const NIGHT: Stone = Stone { cut: (610.0, 270.0), fine: false, smoke: rgb(0x6d6488), gold: [rgb(0xc48a24), rgb(0xf0b93c), rgb(0xfff3c8)] };

fn inlay(c: &mut Canvas, still: &mut Vec<[f32; 4]>, t: f32, stone: &Stone) {
    let (w, h) = (c.w as usize, c.h as usize);
    if still.len() != w * h {
        // the stone never moves, so it is worked out once and only lit from then on
        *still = c.once(|x, y| slab(x + stone.cut.0, y + stone.cut.1, stone.fine));
        // the folds stretch it in places, and a vein is as wide there as anywhere
        let off: Vec<f32> = still.iter().map(|dot| dot[0]).collect();
        for y in (1..h - 1).filter(|_| !stone.fine) {
            for x in 1..w - 1 {
                let at = y * w + x;
                let across = (off[at + 1] - off[at]).abs().max((off[at] - off[at - 1]).abs());
                let down = (off[at + w] - off[at]).abs().max((off[at] - off[at - w]).abs());
                still[at][0] /= across.hypot(down).clamp(0.6, 2.2);
            }
        }
    }
    let dots: &[[f32; 4]] = still;
    let [deep, mid, high] = stone.gold;
    let run = c.w + c.h * 0.5 + 220.0;
    c.wash(|x, y| {
        let [off, half, smoke, much] = dots[y as usize * w + x as usize];
        let along = x * 0.91 + y * 0.41;
        let line = (half - off + 0.5).clamp(0.0, 1.0) * much;
        let grey = stone.smoke;
        if line <= 0.0 {
            return (grey, smoke);
        }
        // light pours along the grain, and the gold flickers a little where it is not
        let lit = [0.0, 0.5].map(|lag| (-(((t * 36.0 + lag * run) % run - 80.0 - along) / 20.0).powi(2)).exp());
        let lit = lit[0].max(lit[1]) * 0.95 + 0.25 * noise(along * 0.07 - t * 0.6, y * 0.05);
        let round = (off / half.max(0.5)).min(1.0);
        let gold = mix(mix(mid, deep, round * 0.8), high, lit.min(1.0) * (1.0 - round * 0.45));
        (mix(grey, gold, (line * 1.6).min(1.0)), line.max(smoke))
    });
}

// ---- porcelain ----

fn seigaiha(c: &mut Canvas, t: f32, zoom: f32) {
    let (w, h) = (c.w, c.h);
    let (r, step) = (15.0 * zoom, 6.6 * zoom);
    let (ink, wash, pale) = (rgb(0x1f4fa8), rgb(0x5b8bd8), rgb(0xdce8f8));
    let tall = (h * 0.5).clamp(24.0, 96.0 * zoom);
    c.wash(|x, y| {
        // the sea is deepest at the foot and its top edge comes and goes like a tide
        let edge = tall * (0.78 + 0.22 * (x * 0.017 + t * 0.35).sin() * (x * 0.006 - t * 0.13).cos());
        let depth = (h - y) / edge;
        if depth >= 1.0 {
            return (ink, 0.0);
        }
        let first = (((h - y - r) / step).floor() - 1.0).max(-1.0) as i32;
        for row in first..first + 6 {
            let shift = if row.rem_euclid(2) == 0 { 0.0 } else { r };
            let i = ((x - shift) / (r * 2.0)).round();
            let bob = (t * 1.3 - i * 0.7 + row as f32 * 0.9).sin() * 1.3;
            let (dx, dy) = (x - shift - i * r * 2.0, y - (h - row as f32 * step + bob));
            let d = dx.hypot(dy);
            if d > r {
                continue;
            }
            // rings of ink, and a wash of blue pooling under each
            let mut much: f32 = 0.0;
            for (ring, wide) in [(0.95, 1.5), (0.7, 1.0), (0.46, 1.0), (0.2, 1.6)] {
                much = much.max((wide / 2.0 - (d - ring * r).abs() + 0.5).clamp(0.0, 1.0));
            }
            let pool = smooth(0.1, 1.0, d / r);
            let shine = smooth(0.75, 1.0, (x * 0.02 - t * 0.5 + row as f32 * 0.25).sin());
            let base = mix(pale, wash, pool * 0.62 * (1.0 - shine * 0.6));
            let color = mix(base, mix(ink, wash, depth * 0.55 + shine * 0.3), much);
            return (color, smooth(1.0, 0.5, depth) * 0.95);
        }
        (ink, 0.0)
    });
    // gulls over it
    for bird in 0..(w / 130.0) as usize + 1 {
        let run = w + 60.0;
        let x = (t * (6.0 + bird as f32) + chance(bird, 90) * run) % run - 30.0;
        let y = h * (0.12 + 0.3 * chance(bird, 91)) + (t * 0.6 + bird as f32).sin() * 3.0;
        gull(c, (x, y), 5.0 + chance(bird, 92) * 2.0, t + bird as f32 * 1.7, ink, 0.85);
    }
}

/// a bird far off: two wings that beat for a while and then glide
fn gull(c: &mut Canvas, at: Point, span: f32, t: f32, color: Rgb, much: f32) {
    let beat = (t * 6.0).sin() * smooth(-0.3, 0.4, (t * 0.55).sin());
    for side in [-1.0, 1.0] {
        let elbow = (at.0 + side * span * 0.45, at.1 - span * (0.28 + beat * 0.2));
        let tip = (at.0 + side * span, at.1 - span * (0.12 + beat * 0.5));
        c.stroke(at, elbow, (1.8, 1.5), color, much);
        c.stroke(elbow, tip, (1.5, 0.5), color, much);
    }
}

// ---- sakura ----

/// a mountain a long way off with snow on it, and the cherry trees along the valley
fn valley(c: &mut Canvas, t: f32, zoom: f32) {
    let (w, h) = (c.w, c.h);
    let tall = (h * 0.36).min(62.0 * zoom);
    let (middle, half) = (w * 0.17, tall * 1.55);
    let foot = h - tall * 0.12;
    let paper = c.paper;
    c.shape((middle - half, foot - tall), (middle + half, h), |x, y| {
        let out = ((x - middle).abs() / half).min(1.0);
        // steep at the top and running out flat, with the tip of it blown off
        let top = foot - tall * (1.0 - out).powf(1.75).min(0.86) - noise(x * 0.21, 4.0) * 1.6;
        let there = (y - top + 0.5).clamp(0.0, 1.0);
        let down = (y - foot + tall) / tall;
        let line = 0.40 + 0.13 * noise(x * 0.24 / zoom, 9.0) + 0.05 * (x * 0.55 / zoom).sin();
        let shade = smooth(-0.1, 0.25, (x - middle) / half + (noise(x * 0.12, y * 0.1) - 0.5) * 0.2);
        let rock = mix(rgb(0xcfa9c9), rgb(0xb48fbb), shade);
        let snow = mix(rgb(0xffffff), rgb(0xead9ec), shade);
        let color = mix(snow, rock, smooth(line - 0.02, line + 0.03, down));
        // its foot is in haze
        (mix(color, paper, smooth(0.45, 1.0, down) * 0.8), there * 0.9)
    });
    for (row, colors) in [(rgb(0xf6c3d2), rgb(0xfbdce5)), (rgb(0xec9ab4), rgb(0xf8c4d3))].into_iter().enumerate() {
        let near = row as f32;
        let step = (8.0 + near * 3.0) * zoom;
        for tree in 0..(w / step) as usize + 2 {
            let seed = tree * 7 + row * 101;
            let r = (4.6 + near * 1.8 + chance(seed, 1) * 3.2) * zoom.min(h / 70.0);
            let x = (tree as f32 + (chance(seed, 2) - 0.5) * 1.1) * step + wind(t, tree as f32 * step) * 0.5;
            let y = h - (1.0 - near) * r * 1.1 + 1.0 - chance(seed, 3) * 5.0 * zoom;
            c.disc((x, y), r, colors.0, 1.0);
            c.disc((x - r * 0.25, y - r * 0.32), r * 0.62, colors.1, 0.9);
            c.disc((x + r * 0.45, y - r * 0.1), r * 0.3, colors.1, 0.6);
        }
    }
}

fn bough(c: &mut Canvas, home: &Home, t: f32, zoom: f32) {
    let Patch { x, y, w, h } = home.patch;
    let (bark, lit) = (rgb(0x6d4350), rgb(0xa67583));
    let reach = (w - 12.0).min(118.0 * zoom);
    let joints = ((reach / 13.0 / zoom) as usize).max(4);
    // a longer bough has bigger flowers on it
    let big = (reach / 80.0).clamp(0.85, 1.3 * zoom);
    let at = |i: usize| {
        let p = i as f32 / joints as f32;
        let sway = wind(t, x + w) * p * p * 1.6;
        (x + w - reach * p, y + 5.0 + p * h * 0.22 + (chance(home.seed + i, 7) - 0.5) * 4.0 + sway)
    };
    let mut flowers = Vec::new();
    for i in 0..joints {
        let (from, to) = (at(i), at(i + 1));
        let thick = |i: usize| (3.4 + reach * 0.016) * (1.0 - i as f32 / joints as f32) + 0.9;
        c.stroke(from, to, (thick(i), thick(i + 1)), bark, 1.0);
        c.stroke((from.0, from.1 - 0.8), (to.0, to.1 - 0.6), (thick(i) * 0.35, thick(i + 1) * 0.35), lit, 0.9);
        // a twig off each joint, one up and the next down
        let seed = home.seed * 13 + i;
        let down = if i % 3 == 1 { -0.25 } else { 0.75 };
        let long = (h * 0.3 + chance(seed, 9) * h * 0.24) * down;
        let sway = wind(t + 0.4, to.0) * (1.0 + long.abs() * 0.07);
        let end = (to.0 - 5.0 - chance(seed, 10) * 5.0 + sway, (to.1 + long).clamp(y + 5.5, y + h - 6.0));
        c.stroke(to, end, (1.6, 0.8), bark, 1.0);
        if i % 2 == 0 {
            flowers.push(((to.0, to.1 + 1.0), 4.2 * big, seed));
        }
        flowers.push((end, 5.4 * big, seed + 50));
        // and a bud
        let bud = (from.0 * 0.4 + to.0 * 0.6 + 2.0, from.1 * 0.4 + to.1 * 0.6 - 3.0);
        c.leaf((bud.0, bud.1 + 2.0), (bud.0 - 1.0, bud.1 - 2.0), 2.6, 0.5, (rgb(0xb84c74), rgb(0xe98fae)), 1.0);
    }
    for (at, r, seed) in flowers {
        let pink = [(0xf07ea2, 0xfbcad8), (0xe56a92, 0xf7b2c6), (0xf59ab5, 0xfddde6)][seed % 3];
        flower(c, at, r, seed as f32 + wind(t, at.0) * 0.08, 5, (rgb(pink.0), rgb(pink.1)), rgb(0xc23f6d));
    }
}

/// what the wind carries, and how it carries it
struct Drift {
    /// one of them to so many dots, and never more than so many
    sparse: f32,
    most: usize,
    long: f32,
    /// how wide it is for its length
    wide: f32,
    /// how fast it falls, for how fast it is blown along
    heavy: f32,
    colors: [Rgb; 3],
}

const BLOSSOM: Drift =
    Drift { sparse: 620.0, most: 260, long: 2.0, wide: 1.5, heavy: 1.0, colors: [rgb(0xe8799d), rgb(0xf9c3d2), rgb(0xf3a2ba)] };
const LEAVES: Drift =
    Drift { sparse: 2600.0, most: 60, long: 2.9, wide: 0.75, heavy: 0.8, colors: [rgb(0x7fa544), rgb(0xb9cf7c), rgb(0xd3b45e)] };
/// loose petals over a garden, few and small
const POLLEN: Drift =
    Drift { sparse: 2300.0, most: 70, long: 1.5, wide: 1.5, heavy: 0.6, colors: [rgb(0xf2b04a), rgb(0xf6c56f), rgb(0xf3a48f)] };

fn drift(c: &mut Canvas, t: f32, what: &Drift, zoom: f32) {
    let (w, h) = (c.w, c.h);
    for petal in 0..((w * h / what.sparse / zoom) as usize).min(what.most) {
        // the near ones are bigger and fall faster
        let near = chance(petal, 21);
        let run = h + 16.0;
        let fall = t * (4.5 + near * 6.0) * what.heavy + chance(petal, 22) * run;
        let turn = (fall / run).floor() as usize;
        let y = fall % run - 8.0;
        let along = t * (4.0 + near * 5.0) + chance(petal, 23 + turn % 7) * (w + 20.0);
        let x = w + 10.0 - (along + (t * 1.1 + petal as f32).sin() * 5.0).rem_euclid(w + 20.0);
        let spin = t * (0.8 + chance(petal, 24) * 1.4) + petal as f32;
        let r = (what.long + near * 1.6) * zoom.sqrt();
        let (dx, dy) = (spin.cos() * r, spin.sin() * r * 0.75);
        let flat = 0.45 + 0.55 * (spin * 1.7).sin().abs();
        let colors = (what.colors[0], mix(what.colors[1], what.colors[2], chance(petal, 25)));
        c.leaf((x - dx, y - dy), (x + dx, y + dy), r * what.wide * flat, 0.6, colors, 0.5 + near * 0.5);
    }
}

// ---- matcha ----

/// hills behind the bamboo, each paler than the one before it, with mist lying between
fn misty(c: &mut Canvas, t: f32, zoom: f32) {
    let (w, h) = (c.w as usize, c.h);
    let tall = (h * 0.3).min(52.0 * zoom);
    let colors = [rgb(0xd3e3b8), rgb(0xbdd59b), rgb(0xa5c37e)];
    let tops: Vec<[f32; 3]> = (0..w)
        .map(|x| {
            let x = x as f32 / zoom;
            std::array::from_fn(|k| {
                let k = k as f32;
                let rise = noise(x * (0.018 + k * 0.004) + k * 17.0, 2.0) * 0.75 + noise(x * 0.06 + k * 5.0, 7.0) * 0.12;
                h - tall * (0.62 - k * 0.24 + rise * (0.5 - k * 0.08))
            })
        })
        .collect();
    let paper = c.paper;
    c.wash_below(tops.iter().flatten().copied().fold(h, f32::min) - 1.0, |x, y| {
        let mut out = (paper, 0.0f32);
        for (k, top) in tops[x as usize].iter().enumerate() {
            let there = (y - top + 0.5).clamp(0.0, 1.0);
            if there <= 0.0 {
                continue;
            }
            let lies = 0.55 + 0.45 * noise(x * 0.03 / zoom - t * 0.12 + k as f32 * 9.0, y * 0.08);
            let color = mix(colors[k], paper, smooth(0.0, tall * 0.34, y - top) * lies);
            out = (mix(out.0, color, there), out.1.max(there));
        }
        out
    });
}

fn grove(c: &mut Canvas, home: &Home, t: f32, zoom: f32) {
    let Patch { x, y, w, h } = home.patch;
    let foot = y + h;
    let canes = ((w - 14.0) / (15.0 * zoom)).max(1.0) as usize;
    // the far canes first, paler than the near ones
    for depth in [0.0, 1.0] {
        for i in (0..canes).filter(|i| (i + home.seed) % 2 == depth as usize) {
            let seed = home.seed * 23 + i;
            let near = depth;
            let fade = 0.42 + near * 0.58;
            let bx = x + 8.0 + (i as f32 + 0.5) * (w - 16.0) / canes as f32 + (chance(seed, 1) - 0.5) * 5.0;
            let tall = (h - 4.0) * (0.66 + chance(seed, 2) * 0.34);
            let bend = wind(t, bx) * tall * 0.035 + (chance(seed, 3) - 0.5) * 5.0;
            let lean = |up: f32| bx + bend * (up / tall).powi(2);
            let thick = (1.6 + near * 1.6) * zoom;
            let (dark, body, light) = (rgb(0x4f7a2a), rgb(0x86ad4b), rgb(0xc9dc93));
            let node = (9.5 + chance(seed, 4) * 3.0) * zoom;
            let mut up = 0.0;
            let mut joint = 0;
            while up < tall {
                let next = (up + node).min(tall);
                let (a, b) = ((lean(up), foot - up), (lean(next), foot - next + 0.7));
                c.stroke(a, b, (thick, thick), body, fade);
                let side = thick * 0.3;
                c.stroke((a.0 + side, a.1), (b.0 + side, b.1), (thick * 0.4, thick * 0.4), dark, fade * 0.7);
                c.stroke((a.0 - side, a.1), (b.0 - side, b.1), (thick * 0.3, thick * 0.3), light, fade);
                c.stroke((b.0 - thick * 0.6, b.1), (b.0 + thick * 0.6, b.1), (0.9, 0.9), dark, fade);
                joint += 1;
                if joint > 1 && !(joint + seed).is_multiple_of(3) {
                    let side = if (joint + seed).is_multiple_of(2) { 1.0 } else { -1.0 };
                    let flutter = (t * 2.1 + up * 0.3 + seed as f32).sin() * 0.7 + wind(t, bx + up) * 0.9;
                    let twig = (b.0 + side * 4.0 * zoom, b.1 - 2.4 * zoom);
                    c.stroke(b, twig, (0.9, 0.7), dark, fade);
                    for (long, drop) in [(8.5, -4.6), (11.0, 0.6), (8.0, 6.4)] {
                        let tip = (twig.0 + side * long * zoom, twig.1 + drop * zoom + flutter);
                        let greens = if drop > 0.0 { (rgb(0x5d8a2f), rgb(0xa9c96b)) } else { (rgb(0x456f1f), rgb(0x86b04a)) };
                        c.leaf(twig, tip, 2.1 * zoom, 0.4, greens, fade);
                    }
                }
                up = next;
            }
            // the top of a cane is a spray of its own
            let crown = (lean(tall), foot - tall);
            for (out, rise) in [(-6.5, 1.0), (6.0, 0.4), (1.2, 3.8)] {
                let tip = (crown.0 + out * zoom + wind(t, bx) * 1.4, crown.1 - rise * zoom);
                c.leaf(crown, tip, 2.0 * zoom, 0.4, (rgb(0x5d8a2f), rgb(0xa9c96b)), fade);
            }
        }
    }
}

// ---- dusk ----

fn sky(c: &mut Canvas, home: &Home, t: f32, zoom: f32) {
    let Patch { x, y, w, h } = home.patch;
    let middle = (x + w / 2.0, y + h / 2.0);
    if home.slot == 0 {
        let r = (h.min(w) * 0.34).min(15.0 * zoom);
        let sun = (middle.0, middle.1 + (t * 0.2).sin() * 1.0);
        c.glow(sun, (h.min(w) * 0.5).min(r * 1.9), rgb(0xffa36b), 0.55 + (t * 0.8).sin() * 0.06);
        c.shape((sun.0 - r - 1.0, sun.1 - r - 1.0), (sun.0 + r + 1.0, sun.1 + r + 1.0), |px, py| {
            let down = (py - sun.1) / r;
            let color = mix(rgb(0xffc65c), rgb(0xe2476a), smooth(-0.9, 0.9, down));
            // bands of haze across the lower half, sinking slowly
            let band = ((py - t * 0.9) * TAU / (5.5 * zoom)).sin();
            let haze = smooth(0.1, 0.9, down) * smooth(0.35, 0.8, band) * 0.75;
            (color, (r - (px - sun.0).hypot(py - sun.1) + 0.5).clamp(0.0, 1.0) * (1.0 - haze))
        });
        for (n, off) in [(0, 0.35), (1, -0.25)] {
            let drift = (t * 0.12 + n as f32 * 2.0).sin() * 6.0;
            streak(c, (sun.0 + drift + off * w * 0.5, sun.1 + off * h * 0.6), w * 0.24, rgb(0xf9b9a0));
        }
        return;
    }
    if home.slot % 2 == 1 {
        // a skein going home, over and over, each time a little higher or lower
        let (turn, at) = round(t, w / 9.0 + 6.0, home.slot as f32 * 0.29);
        let much = smooth(0.0, 0.16, at) * smooth(1.0, 0.84, at);
        let lead = (x + 24.0 * zoom + at * (w - 30.0 * zoom), middle.1 + (chance(turn, 4) - 0.5) * h * 0.2 - at * 4.0);
        c.group((x, y), (x + w, y + h), much, |c| {
            for bird in 0..5usize {
                let back = bird.div_ceil(2) as f32;
                let side = if bird % 2 == 0 { 1.0 } else { -1.0 };
                let at = (lead.0 - back * 8.0 * zoom, lead.1 + side * back * 3.6 * zoom + (t + bird as f32).sin() * 0.7);
                gull(c, at, 4.6 * zoom, t + back * 0.17, rgb(0x6b3f73), 1.0);
            }
        });
        return;
    }
    for n in 0..3 {
        let k = n as f32;
        let drift = (t * 0.1 + k * 2.3 + home.seed as f32).sin() * w * 0.12;
        let color = [rgb(0xf4a08a), rgb(0xe99ab5), rgb(0xf7bd8c)][n];
        streak(c, (middle.0 + drift, y + h * (0.28 + 0.22 * k)), w * (0.3 - 0.05 * k), color);
    }
}

/// a long thin cloud, lit from below
fn streak(c: &mut Canvas, at: Point, long: f32, color: Rgb) {
    for (off, up, size) in [(-0.35, 0.6, 0.6), (0.3, -0.9, 0.62), (0.0, 0.0, 1.0)] {
        c.oval((at.0 + off * long, at.1 + up), long * size, 1.9, 0.0, mix(color, WHITE, if up < 0.0 { 0.35 } else { 0.1 }), 0.8);
    }
}

fn hills(c: &mut Canvas, t: f32, zoom: f32) {
    let (w, h) = (c.w as usize, c.h);
    let colors = [rgb(0xf6b48f), rgb(0xe58b8d), rgb(0xb5688f), rgb(0x74487f)];
    let tall = (h * 0.34).min(64.0 * zoom);
    // far hills drift more slowly than near ones, as they do from a train
    let tops: Vec<[f32; 4]> = (0..w)
        .map(|x| {
            std::array::from_fn(|k| {
                let near = k as f32;
                let at = x as f32 / zoom * (0.012 + near * 0.004) + t * (0.012 + near * 0.012) + near * 21.0;
                h - tall * (0.95 - near * 0.23) * (0.12 + 0.9 * smooth(0.1, 0.9, noise(at * 1.7, near))) - (noise(at * 9.0, near) - 0.5) * 3.0
            })
        })
        .collect();
    c.wash(|x, y| {
        let tops = &tops[x as usize];
        let mut out = (colors[0], 0.0f32);
        for (k, top) in tops.iter().enumerate() {
            let there = (y - top + 0.5).clamp(0.0, 1.0);
            if there > 0.0 {
                // mist lies in the valley at the foot of each
                let mist = smooth(0.0, tall * 0.55, y - top) * 0.55;
                let color = mix(colors[k], rgb(0xfdd9c4), mist);
                out = (mix(out.0, color, there), out.1.max(there * 0.92));
            }
        }
        out
    });
}

// ---- koi ----

/// light on the bottom of a pond
fn shimmer(c: &mut Canvas, t: f32) {
    c.wash(|x, y| {
        let warp = noise(x * 0.03 + t * 0.12, y * 0.04) * 4.0;
        let a = noise(x * 0.055 + warp * 0.4, y * 0.075 - t * 0.16);
        let lit = 1.0 - ((a - 0.5).abs() * 13.0).min(1.0);
        (rgb(0x3f9a86), lit * lit * 0.15)
    });
}

/// a koi from above. it is worked out in the fish's own measure, nose to tail, and the
/// whole of it bends along one wave
fn koi(c: &mut Canvas, at: Point, angle: f32, t: f32, kind: usize, big: f32) {
    let (white, orange, ink) = (rgb(0xfdf3e6), rgb(0xf4622a), rgb(0x1d2430));
    let (base, patch, spots) = match kind % 4 {
        0 => (white, orange, false),
        1 => (rgb(0xf6a93a), rgb(0xffd27a), false),
        2 => (white, rgb(0xe2452b), true),
        _ => (rgb(0xf0713a), rgb(0xfcefe0), false),
    };
    let long = 27.0 * big;
    let fan = 11.0 * big;
    let (sin, cos) = angle.sin_cos();
    // how far to the side the spine is, so far back from the nose
    let bend = |back: f32| {
        let s = back / long;
        (t * 5.2 - s * 3.4).sin() * (0.35 + s * s * 2.5) * big
    };
    let world = |back: f32, side: f32| {
        let (u, v) = (long * 0.45 - back, side + bend(back));
        (at.0 + u * cos - v * sin, at.1 + u * sin + v * cos)
    };
    // its shadow on the bottom
    c.oval((at.0 + 3.0 * big, at.1 + 6.0 * big), 14.0 * big, 3.4 * big, angle, rgb(0x040f0e), 0.4);
    let fin = mix(base, WHITE, 0.25);
    let scull = (t * 2.6).sin() * 1.6;
    for side in [-1.0, 1.0] {
        c.leaf(world(8.0 * big, side * 3.4 * big), world((13.5 + scull * side) * big, side * 10.0 * big), 5.4 * big, 0.66, (fin, mix(fin, base, 0.4)), 0.82);
        c.leaf(world(17.5 * big, side * 2.6 * big), world(21.5 * big, side * 6.0 * big), 3.0 * big, 0.6, (fin, base), 0.75);
    }
    let far = long + fan;
    c.shape((at.0 - far, at.1 - far * 0.7), (at.0 + far, at.1 + far * 0.7), |x, y| {
        let (dx, dy) = (x - at.0, y - at.1);
        let back = long * 0.45 - (dx * cos + dy * sin);
        if !(-1.0..=long + fan).contains(&back) {
            return (base, 0.0);
        }
        let side = dy * cos - dx * sin - bend(back);
        let s = (back / long).max(0.0);
        if s > 0.94 {
            // the tail: two lobes of thin silk
            let p = (back - long * 0.94) / (fan + long * 0.06);
            let half = (0.9 + p * 5.6) * big;
            let notch = 1.0 - smooth(0.45, 1.0, p) * smooth(2.6, 0.0, side.abs());
            let ray = 0.8 + 0.2 * (side * 2.2).sin();
            return (mix(patch, fin, 0.3 + p * 0.6), (half - side.abs() + 0.5).clamp(0.0, 1.0) * notch * smooth(1.05, 0.7, p) * ray * 0.95);
        }
        let half = big * if s < 0.3 { 5.1 * (s / 0.3 * PI / 2.0).sin().max(0.0).powf(0.62) } else { 5.1 * (1.0 - ((s - 0.3) / 0.7).powf(1.55) * 0.82) };
        let inside = (half - side.abs() + 0.5).clamp(0.0, 1.0);
        let mark = noise(back * 0.21 + kind as f32 * 7.3, side * 0.16 + kind as f32 * 3.1 + 20.0);
        let mut color = mix(base, patch, smooth(0.47, 0.56, mark));
        if spots {
            color = mix(color, ink, smooth(0.66, 0.72, noise(back * 0.33 + 40.0, side * 0.3 + kind as f32)));
        }
        // rounder for being darker at the sides, with the fin along its back
        let edge = side.abs() / half.max(0.1);
        color = mix(color, mix(color, ink, 0.5), smooth(0.45, 1.05, edge) * 0.7);
        let ridge = smooth(0.9, 0.2, side.abs()) * smooth(0.3, 0.4, s) * smooth(0.72, 0.6, s);
        color = mix(color, mix(patch, ink, 0.25), ridge * 0.6);
        let eye = (back - 3.6 * big).hypot(side.abs() - 2.7 * big);
        (mix(color, ink, smooth(1.2, 0.5, eye)), inside)
    });
}

/// a leaf on the water: a round of green with a wedge out of it, and its veins
fn pad(c: &mut Canvas, at: Point, r: f32, turn: f32) {
    c.disc((at.0 + 1.5, at.1 + 2.5), r, rgb(0x040f0e), 0.35);
    c.shape((at.0 - r - 1.0, at.1 - r - 1.0), (at.0 + r + 1.0, at.1 + r + 1.0), |x, y| {
        let (dx, dy) = (x - at.0, y - at.1);
        let d = dx.hypot(dy);
        let a = (dy.atan2(dx) - turn).rem_euclid(TAU);
        // the wedge is about a tenth of the way round
        let gap = a.min(TAU - a) * d;
        let there = (r - d + 0.5).clamp(0.0, 1.0) * smooth(d * 0.24 - 0.5, d * 0.24 + 0.6, gap);
        let vein = (a * 9.0 / 2.0).sin().abs() * d / 4.5;
        let lit = 0.5 - (dx + dy) / r * 0.3;
        let mut color = mix(rgb(0x1f6b4e), rgb(0x57b482), lit);
        color = mix(color, rgb(0x9bdcae), smooth(0.7, 0.1, vein) * 0.5 * smooth(0.0, 0.5, d / r));
        color = mix(color, rgb(0xa9e0b4), smooth(r - 1.6, r - 0.4, d) * 0.55);
        (color, there)
    });
}

fn pond(c: &mut Canvas, home: &Home, t: f32, zoom: f32) {
    let Patch { x, y, w, h } = home.patch;
    let middle = y + h / 2.0;
    if home.slot % 3 == 2 {
        // lilies, with a flower on the biggest
        let float = |n: f32| ((t * 0.35 + n).sin() * 1.0, (t * 0.5 + n * 2.0).cos() * 0.6);
        let r = (h * 0.36).min(9.5 * zoom);
        let main = (x + w * 0.4 + float(0.0).0, middle + float(0.0).1);
        let (_, age) = round(t, 6.0, chance(home.seed, 5));
        for ring in 0..2 {
            let age = age - ring as f32 * 0.13;
            if age > 0.0 {
                let size = r + age * (h * 0.5 - r - 1.0).max(2.0);
                c.ring(main, size, size, 0.9, rgb(0x7fd0b4), (1.0 - age) * 0.5);
            }
        }
        for (n, (ox, oy, size)) in [(2.1, 0.45, 0.62), (-1.75, -0.35, 0.5), (3.3, -0.4, 0.42)].into_iter().enumerate() {
            let (fx, fy) = float(n as f32 + 1.0);
            let small = r * size;
            let at = (main.0 + ox * r + fx, (main.1 + oy * r + fy).clamp(y + small + 1.0, y + h - small - 2.0));
            if at.0 - small > x + 1.0 && at.0 + small < x + w - 1.0 {
                pad(c, at, small, 2.0 + n as f32 * 1.9);
            }
        }
        pad(c, main, r, 0.5 + (t * 0.2).sin() * 0.08);
        let heart = (main.0 - 0.5, main.1 - 0.5);
        let open = 1.0 + (t * 0.6).sin() * 0.04;
        flower(c, heart, r * 0.78 * open, 0.2, 8, (rgb(0xf27fa8), rgb(0xfff0f4)), rgb(0xf7c04a));
        flower(c, heart, r * 0.46 * open, 0.6, 6, (rgb(0xf7a3c0), WHITE), rgb(0xf9cf5e));
        return;
    }
    // along the longer way and gone, and a while later another comes from the other end
    let tall = h > w;
    let (along, across) = if tall { (h, w) } else { (w, h) };
    let big = (along / 48.0).min(across / 21.0).clamp(0.58, 1.12 * zoom);
    let travel = (along - 42.0 * big).max(2.0);
    let life = travel / (7.0 * big.max(1.0)) + 5.0;
    let (turn, p) = round(t, life, 0.25 + chance(home.seed, 6) * 0.4);
    let way = if (turn + home.seed).is_multiple_of(2) { 1.0 } else { -1.0 };
    let sway = (across / 2.0 - 11.0 * big).clamp(0.0, 9.0).min(travel * 0.12);
    let lag = chance(turn, home.seed) * TAU;
    let path = |p: f32| {
        // there is more of a fish behind its middle than in front of it
        let (on, off) = (way * ((p - 0.5) * travel + 6.5 * big), (p * TAU * 0.8 + lag).sin() * sway);
        if tall { (x + w / 2.0 + off, middle + on) } else { (x + w / 2.0 + on, middle + off) }
    };
    let (from, at, to) = (path(p - 0.02), path(p), path(p + 0.02));
    let angle = (to.1 - from.1).atan2(to.0 - from.0);
    let much = smooth(0.0, 0.14, p) * smooth(1.0, 0.86, p);
    c.group((x, y), (x + w, y + h), much, |c| koi(c, at, angle, t + home.seed as f32, home.slot + turn, big));
}

// ---- tide ----

fn stars(c: &mut Canvas, t: f32, down: f32, color: Rgb) {
    let (w, h) = (c.w, c.h * down);
    for star in 0..((w * h / 420.0) as usize).min(260) {
        let at = (chance(star, 21) * w, chance(star, 22).powf(1.4) * h);
        let big = chance(star, 23);
        let shine = 0.55 + 0.45 * (t * (0.7 + chance(star, 24) * 1.8) + star as f32).sin();
        let tint = mix(color, [rgb(0xffe2b8), rgb(0xb9d2ff)][star % 2], 0.5);
        if big > 0.94 {
            // a few are bright enough to have points
            let long = 2.2 + shine * 1.4;
            c.stroke((at.0 - long, at.1), (at.0 + long, at.1), (0.7, 0.7), tint, shine * 0.6);
            c.stroke((at.0, at.1 - long), (at.0, at.1 + long), (0.7, 0.7), tint, shine * 0.6);
            c.disc(at, 1.0, WHITE, shine);
        } else {
            c.dot(at.0 as i32, at.1 as i32, tint, (0.4 + big * 0.6) * shine);
        }
    }
}

fn moon(c: &mut Canvas, home: &Home, t: f32, zoom: f32) {
    let Patch { x, y, w, h } = home.patch;
    let r = (h.min(w) * 0.3).min(11.0 * zoom);
    let at = (x + w / 2.0, y + h / 2.0);
    c.glow(at, h.min(w) * 0.5, rgb(0x9cc4f5), 0.42 + (t * 0.5).sin() * 0.05);
    c.shape((at.0 - r - 1.0, at.1 - r - 1.0), (at.0 + r + 1.0, at.1 + r + 1.0), |px, py| {
        let (dx, dy) = ((px - at.0) / r, (py - at.1) / r);
        let sea = smooth(0.5, 0.68, cloud((px - at.0) * 1.7 / r + 3.0, (py - at.1) * 1.7 / r + 8.0));
        let color = mix(rgb(0xfdf3d3), rgb(0xcfc3a4), sea * 0.75);
        let shade = smooth(0.25, 1.15, dx * 0.75 + dy * 0.55);
        (mix(color, rgb(0x5a6a92), shade * 0.85), ((1.0 - dx.hypot(dy)) * r + 0.5).clamp(0.0, 1.0))
    });
    // a wisp going across it
    let drift = (t * 0.09).sin() * w * 0.2;
    c.oval((at.0 + drift, at.1 + r * 0.5), w * 0.27, 1.5, 0.0, rgb(0x5f7fb6), 0.5);
}

fn ocean(c: &mut Canvas, t: f32, zoom: f32, moon: Option<(f32, f32)>) {
    let (w, h) = (c.w as usize, c.h);
    let tall = (h * 0.34).min(60.0 * zoom);
    let colors = [rgb(0x16305f), rgb(0x1d4480), rgb(0x265f9f), rgb(0x2f7fb8), rgb(0x3d9cc6)];
    let swell = |x: f32, k: f32| {
        let run = x / zoom * (0.052 - k * 0.006) + t * (0.5 + k * 0.16);
        let lean = run + run.sin() * 0.45;
        lean.sin() * (2.0 + k * 0.7) * zoom + (run * 0.41 + k * 3.0).sin() * (1.2 + k * 0.5) * zoom
    };
    let tops: Vec<[f32; 5]> = (0..w)
        .map(|x| std::array::from_fn(|k| h - tall * (1.0 - k as f32 * 0.19) + 6.0 + swell(x as f32, k as f32)))
        .collect();
    c.wash_below(tops.iter().flatten().copied().fold(h, f32::min) - 1.0, |x, y| {
        let tops = &tops[x as usize];
        let mut out = (colors[0], 0.0f32);
        for (k, top) in tops.iter().enumerate() {
            let there = (y - top + 0.5).clamp(0.0, 1.0);
            if there <= 0.0 {
                continue;
            }
            let under = y - top;
            // light in the lip of the wave, dark at its foot
            let mut color = mix(mix(colors[k], WHITE, 0.16), mix(colors[k], colors[0], 0.55), smooth(0.0, 11.0, under));
            let foam = smooth(1.9, 0.3, under) * smooth(0.3, 0.75, noise(x * 0.07 + t * (0.7 + k as f32 * 0.2), k as f32 * 5.0));
            color = mix(color, rgb(0xdff4ff), foam * (0.4 + k as f32 * 0.13));
            let glint = noise(x * 0.16 - t * 0.5, y * 0.9 + k as f32 * 9.0 + t * 0.35);
            color = mix(color, rgb(0xa9dcf5), smooth(0.8, 0.97, glint) * 0.3);
            // the moon lays a road on the water, broken up by every wave
            if let Some((middle, much)) = moon {
                let down = (y - (h - tall)) / tall;
                let wide = (5.0 + down * 13.0) * zoom;
                let off = (x - middle + (y * 0.5 + t * 1.3).sin() * 2.0).abs() / wide;
                if off < 1.0 {
                    let broken = noise(x * 0.13 / zoom + t * 0.3, y * 0.8 - t * 1.1 + k as f32 * 3.0);
                    color = mix(color, rgb(0xfdf0c8), smooth(0.36, 0.66, broken) * (1.0 - off * off) * 0.85 * much);
                }
            }
            out = (mix(out.0, color, there), out.1.max(there));
        }
        out
    });
    boat(c, t, zoom, |x| h - tall * 0.81 + 6.0 + swell(x, 1.0));
}

/// one small sail with a lantern in it, a long time crossing
fn boat(c: &mut Canvas, t: f32, zoom: f32, water: impl Fn(f32) -> f32) {
    let big = zoom.min(c.h / 80.0).max(0.6);
    let run = c.w + 60.0 * big;
    let x = (t * 1.5 + run * 0.78).rem_euclid(run) - 30.0 * big;
    let y = water(x);
    let tilt = ((water(x + 5.0) - water(x - 5.0)) / 10.0).clamp(-0.4, 0.4);
    let at = |along: f32, up: f32| (x + (along + up * tilt) * big, y + (along * tilt - up) * big);
    let (wood, sail, lit) = (rgb(0x3a2430), rgb(0xf3e6cf), rgb(0xffc873));
    c.glow(at(-3.0, 3.0), 11.0 * big, lit, 0.4 + (t * 2.3).sin() * 0.05);
    for n in 0..9 {
        // the sail, row by row, bellied by the wind
        let p = n as f32 / 8.0;
        let belly = (p * PI).sin() * 1.6;
        c.stroke(at(1.0, 3.0 + p * 13.0), at(1.8 + (1.0 - p) * 6.5 + belly, 3.0 + p * 12.0), (1.7 * big, 1.7 * big), mix(mix(sail, lit, 0.35), sail, p), 1.0);
    }
    c.stroke(at(0.0, 1.0), at(0.0, 17.0), (1.1, 0.8), wood, 1.0);
    c.stroke(at(-7.0, 1.6), at(8.0, 1.6), (1.6 * big, 1.6 * big), rgb(0x7a4a45), 1.0);
    c.stroke(at(-5.5, 0.2), at(6.2, 0.2), (2.2 * big, 2.2 * big), wood, 1.0);
    c.disc(at(-3.0, 4.0), 1.3 * big, rgb(0xffe3a8), 1.0);
    for n in 0..4 {
        // and the lantern again in the water, in pieces
        let down = 2.5 + n as f32 * 1.9;
        let sway = (t * 2.0 + n as f32 * 1.7).sin() * 1.3;
        c.stroke((x + (sway - 5.0) * big, y + down * big), (x + (sway - 1.0) * big, y + down * big), (0.9, 0.9), lit, 0.6 - n as f32 * 0.13);
    }
}

// ---- rain ----

/// a row of houses along a wet street, somebody still up in some of them
fn street(c: &mut Canvas, t: f32, zoom: f32) {
    let (w, h) = (c.w, c.h);
    let kerb = h - (h * 0.09).min(13.0 * zoom);
    let tall = (h * 0.27).min(38.0 * zoom);
    // which house stands at each dot along, how far in from its left wall, and how wide it is
    let row = |seed: usize| {
        let mut out = Vec::with_capacity(w as usize);
        let mut house = seed;
        while out.len() < w as usize {
            let wide = ((19.0 + chance(house, 91) * 17.0) * zoom) as usize;
            out.extend((0..wide).map(|x| (house, x as f32, wide as f32)));
            house += 1;
        }
        out
    };
    let rows = [row(500), row(900)];
    let paper = c.paper;
    let town = |x: f32, y: f32| {
        let mut out = (paper, 0.0f32);
        for (near, row) in rows.iter().enumerate() {
            let (house, along, wide) = row[(x.max(0.0) as usize).min(row.len() - 1)];
            let high = tall * if near == 0 { 0.7 + chance(house, 92) * 0.3 } else { 0.34 + chance(house, 92) * 0.3 };
            let slope = (along - wide / 2.0).abs() / (wide / 2.0);
            // a pitched roof, and on some of them a chimney
            let roof = (5.0 + chance(house, 93) * 5.0) * zoom.min(h / 90.0);
            let mut top = kerb - high + slope * roof;
            let chimney = wide * (0.22 + chance(house, 94) * 0.1);
            if chance(house, 95) > 0.45 && (along - chimney).abs() < 1.6 * zoom {
                top = top.min(kerb - high - 1.0 * zoom);
            }
            let there = (y - top + 0.5).clamp(0.0, 1.0);
            if there <= 0.0 {
                continue;
            }
            let wall = if near == 0 { rgb(0x222d3c) } else { rgb(0x2b3848) };
            // the wet edge of the roof has the sky on it
            let mut color = mix(rgb(0x53687f), wall, smooth(0.0, 2.2, y - top));
            let (bay, floor) = (7.0 * zoom, 9.0 * zoom);
            let rooms = ((wide - 5.0 * zoom) / bay).floor().max(1.0);
            let left = (wide - rooms * bay) / 2.0;
            let (column, level) = (((along - left) / bay).floor(), ((kerb - y) / floor).floor());
            let under = kerb - (level + 1.0) * floor > kerb - high + roof;
            if under && (0.0..rooms).contains(&column) {
                let (px, py) = ((along - left) / bay - column, (kerb - y) / floor - level);
                if (0.24..0.76).contains(&px) && (0.3..0.8).contains(&py) {
                    let id = house * 17 + column as usize * 5 + level as usize;
                    // lights go on and off, one at a time and not often
                    let up = smooth(0.5, 0.56, noise(t * 0.035 + chance(id, 97) * 50.0, id as f32));
                    let lamp = [rgb(0xf6c27a), rgb(0xf0a765), rgb(0xffdca0)][id % 3];
                    color = mix(rgb(0x18202c), mix(lamp, rgb(0xb5683f), py * 0.4), up * if near == 0 { 0.7 } else { 0.95 });
                }
            }
            out = (mix(out.0, color, there), out.1.max(there));
        }
        out
    };
    c.wash_below(kerb - tall - 3.0 * zoom, |x, y| {
        if y < kerb {
            return town(x, y);
        }
        // the street has all of it again, upside down and shaken
        let down = y - kerb;
        let shake = (y * 1.1 + t * 2.4).sin() * (0.6 + down * 0.14) + (noise(x * 0.2, y * 0.7 - t) - 0.5) * 2.5;
        let (color, much) = town(x + shake, kerb - 1.0 - down * 2.1);
        let wet = mix(rgb(0x1b2531), color, much * 0.55 * (1.0 - down / (h - kerb + 1.0) * 0.5));
        (mix(rgb(0x5a6f86), wet, smooth(0.0, 1.6, down)), 1.0)
    });
}

fn rain(c: &mut Canvas, t: f32, zoom: f32) {
    let (w, h) = (c.w, c.h);
    street(c, t, zoom);
    // street lamps, each with its own round of lit rain
    let foot = h - (h * 0.05).min(7.0 * zoom);
    let high = (h * 0.3).min(40.0 * zoom);
    let apart = 88.0 * zoom;
    for lamp in 0..(w / apart) as usize + 1 {
        let x = (lamp as f32 + 0.3 + chance(lamp, 81) * 0.4) * apart;
        let head = (x + 5.0 * zoom, foot - high);
        let much = 0.5 + 0.04 * (t * 1.7 + lamp as f32 * 2.0).sin();
        let (iron, warm) = (rgb(0x3d4b5c), rgb(0xffc67d));
        c.glow((head.0, head.1 + 2.0), 19.0 * zoom, rgb(0xf2a65a), much);
        c.stroke((x, foot), (x, head.1), (1.5, 1.2), iron, 1.0);
        c.stroke((x, head.1), (head.0, head.1 - 1.0), (1.2, 1.2), iron, 1.0);
        c.oval((head.0, head.1 + 1.0), 2.8 * zoom, 1.7 * zoom, 0.0, rgb(0xffe9c0), 1.0);
        for n in 0..6 {
            let y = foot + n as f32 * 1.3;
            let sway = (t * 2.2 + n as f32 * 1.4).sin() * 1.4;
            c.stroke((head.0 + sway - 2.5, y), (head.0 + sway + 2.5, y), (0.9, 0.9), warm, 0.55 - n as f32 * 0.07);
        }
    }
    for drop in 0..((w * h / 230.0) as usize).min(600) {
        let near = chance(drop, 1);
        let speed = 62.0 + near * 88.0;
        let long = 5.0 + near * 9.0;
        let run = h + 30.0;
        let fall = t * speed + chance(drop, 2) * run;
        let turn = (fall / run) as usize % 997;
        let y = fall % run - 15.0;
        // straight down the middle of a column of dots, so a drop is one clean line
        let x = (chance(drop, 3 + turn) * w).floor() + 0.5;
        // the tail of a drop is thinner than its head
        let color = mix(rgb(0x5f7f9f), rgb(0xcfe4f5), near);
        for part in 0..5 {
            let p = part as f32 / 5.0;
            let end = p + 0.2;
            let at = |p: f32| (x, y - long * (1.0 - p));
            c.stroke(at(p), at(end), (0.8, 1.0), color, (0.2 + near * 0.6) * end * end);
        }
    }
    for ring in 0..(w / 20.0) as usize {
        let (turn, age) = round(t, 1.3 + chance(ring, 5) * 0.8, chance(ring, 6));
        let at = (chance(ring, 7 + turn % 997) * w, h - 2.0 - chance(ring, 8 + turn % 991) * 13.0);
        let wide = 3.0 + (1.0 - (1.0 - age).powi(2)) * 10.0;
        let much = (1.0 - age).powf(1.4);
        c.ring(at, wide, wide * 0.3, 0.8, rgb(0x9dbcd8), much * 0.6);
    }
}

// ---- aurora ----

/// how far the firs stand up out of the near ridge: each a spire with its boughs in steps
fn firs(x: f32) -> f32 {
    [(6.0, 0.0), (8.5, 40.0)]
        .map(|(step, seed)| {
            let tree = (x / step).floor();
            let id = (tree + seed) as usize;
            let off = (x - (tree + 0.35 + chance(id, 61) * 0.3) * step).abs();
            let tall = 4.0 + chance(id, 62) * 9.0;
            let bough = (off / 0.9).floor() * 0.9 * 0.75 + off * 0.25;
            (tall - bough * 3.4).max(0.0)
        })
        .into_iter()
        .fold(0.0, f32::max)
}

fn aurora(c: &mut Canvas, t: f32, zoom: f32) {
    let (w, h) = (c.w as usize, c.h);
    stars(c, t, 0.8, rgb(0xdfe6ff));
    // one falling star every so often
    let (turn, p) = round(t, 11.0, 0.7);
    if p < 0.09 {
        let p = p / 0.09;
        let from = (chance(turn, 3) * c.w * 0.7 + c.w * 0.2, chance(turn, 4) * h * 0.3);
        let head = (from.0 - p * 46.0, from.1 + p * 19.0);
        let tail = (head.0 + 17.0 * (1.0 - p * 0.4), head.1 - 7.0 * (1.0 - p * 0.4));
        c.stroke(tail, head, (0.3, 1.5), WHITE, (p * PI).sin());
    }
    let (green, teal, violet, rose) = (rgb(0x43f0a4), rgb(0x3fb8e8), rgb(0x8d63ee), rgb(0xe070cc));
    // where each curtain hangs in each column, how bright it is there, and how long
    let folds: Vec<[(f32, f32, f32); 3]> = (0..w)
        .map(|x| {
            let x = x as f32;
            std::array::from_fn(|band| {
                let b = band as f32;
                let fold = (x * 0.021 + t * 0.21 + b * 2.4).sin() * 7.0 + (x * 0.0083 - t * 0.12 + b).sin() * 11.0 + (x * 0.053 - t * 0.33 + b).sin() * 2.2;
                let hem = h * (0.32 + 0.15 * b) + fold;
                let ray = 0.5 * noise(x * 0.17 + t * 0.4 + b * 31.0, t * 0.22) + 0.5 * noise(x * 0.42 - t * 0.55, t * 0.35 + b * 11.0);
                let gather = smooth(0.2, 0.75, noise(x * 0.012 - t * 0.07 + b * 13.0, t * 0.05 + b));
                (hem, (0.25 + ray * 0.95) * gather, h * (0.24 + 0.2 * ray))
            })
        })
        .collect();
    c.wash(|x, y| {
        let mut color = [0.0; 3];
        let mut all = 0.0f32;
        for (band, (hem, bright, long)) in folds[x as usize].iter().enumerate() {
            let up = (hem - y) / long;
            if !(-0.12..1.0).contains(&up) {
                continue;
            }
            // sharp along the hem and thinning out upward
            let much = bright * smooth(-0.12, 0.03, up) * (1.0 - up.max(0.0)).powf(1.7);
            let hue = up + band as f32 * 0.16;
            let here = if hue < 0.35 { mix(green, teal, hue / 0.35) } else if hue < 0.7 { mix(teal, violet, (hue - 0.35) / 0.35) } else { mix(violet, rose, (hue - 0.7) / 0.35) };
            for (sum, part) in color.iter_mut().zip(here) {
                *sum += part * much;
            }
            all += much;
        }
        if all <= 0.004 { (green, 0.0) } else { (color.map(|part| part / all), all.min(0.92) * 0.9) }
    });
    // the ridge under it, snow on the tops, and light on the snow
    let tall = (h * 0.24).min(46.0 * zoom);
    let ridge: Vec<[f32; 2]> = (0..w)
        .map(|x| {
            let x = x as f32;
            let jag = |x: f32, s: f32| 1.0 - (noise(x, s) * 2.0 - 1.0).abs();
            [
                h - tall * (0.3 + 0.7 * jag(x / zoom * 0.014 + 3.0, 5.0)) - jag(x * 0.07, 6.0) * 4.0,
                h - tall * (0.08 + 0.3 * jag(x / zoom * 0.02 + 9.0, 2.0)) - firs(x / zoom) * zoom.min(h / 70.0),
            ]
        })
        .collect();
    let light = mix(green, teal, 0.4);
    c.wash_below(ridge.iter().flatten().copied().fold(h, f32::min) - 1.0, |x, y| {
        let [far, near] = ridge[x as usize];
        let there = (y - far + 0.5).clamp(0.0, 1.0);
        let slope = ridge[(x as usize + 1).min(w - 1)][0] - far;
        let snow = smooth(7.0, 1.5, y - far + noise(x * 0.4, 1.0) * 5.0);
        let mut color = mix(rgb(0x1a2550), rgb(0x10183a), smooth(0.0, tall, y - far));
        let face = if slope > 0.0 { mix(rgb(0x8fa4d8), light, 0.45) } else { rgb(0x4d5f9c) };
        color = mix(color, face, snow * 0.8);
        let front = (y - near + 0.5).clamp(0.0, 1.0);
        (mix(color, rgb(0x0a0f24), front), there.max(front))
    });
}

// ---- lagoon ----

fn deep(c: &mut Canvas, t: f32) {
    let (w, h) = (c.w, c.h);
    // light coming down from the top, and the dark at the bottom
    let shafts: Vec<f32> = (0..(w + h) as usize)
        .map(|x| smooth(0.5, 0.95, noise(x as f32 * 0.035 + t * 0.05, t * 0.09)))
        .collect();
    c.wash(|x, y| {
        let down = y / h;
        let shaft = shafts[(x + y * 0.45) as usize % shafts.len()];
        (rgb(0x1d7f9c), shaft * (1.0 - down).powf(1.6) * 0.34)
    });
    // weed along the bottom, lit at the tips
    for weed in 0..(w / 9.0) as usize {
        let x = weed as f32 * 9.0 + chance(weed, 61) * 7.0;
        let tall = 6.0 + chance(weed, 62).powi(2) * 22.0_f32.min(h * 0.3);
        let mut from = (x, h);
        let parts = 6;
        for part in 1..=parts {
            let p = part as f32 / parts as f32;
            let to = (x + (t * 0.9 - p * 2.4 + weed as f32 * 0.6).sin() * p * p * 4.5, h - tall * p);
            let wide = 2.2 * (1.0 - p) + 0.7;
            c.stroke(from, to, (wide + 0.3, wide), mix(rgb(0x0d3b4a), rgb(0x2bb5a8), p * p), 0.85);
            from = to;
        }
        if chance(weed, 63) > 0.6 {
            c.glow(from, 4.5, rgb(0x4ff2e0), 0.35 + 0.3 * (t * 1.2 + weed as f32).sin());
        }
    }
    for speck in 0..((w * h / 520.0) as usize).min(220) {
        let run = h + 8.0;
        let y = h + 4.0 - (t * (1.2 + chance(speck, 71) * 2.6) + chance(speck, 72) * run) % run;
        let x = chance(speck, 73) * w + (t * 0.5 + speck as f32).sin() * 4.0;
        let lit = (t * (0.6 + chance(speck, 74)) + speck as f32 * 1.9).sin() * 0.5 + 0.5;
        let color = [rgb(0x4ff2e0), rgb(0x7a8cff), rgb(0xc77bf0)][speck % 3];
        if speck % 9 == 0 {
            c.glow((x, y), 4.0, color, lit * 0.7);
        }
        c.dot(x as i32, y as i32, mix(color, WHITE, 0.35), 0.15 + lit * 0.7);
    }
}

fn jelly(c: &mut Canvas, home: &Home, t: f32, zoom: f32) {
    let Patch { x, y, w, h } = home.patch;
    let seed = home.seed;
    let hues = [(0x4ff2e0, 0x2a7fd8), (0xf08be0, 0x7a4fe0), (0x8fa2ff, 0x4a45c8), (0x8ff5c6, 0x1f9fa8)][home.slot % 4];
    let (bright, dark) = (rgb(hues.0), rgb(hues.1));
    let big = (h.min(w * 1.5) * 0.17).clamp(5.0, 9.5 * zoom);
    let beat = t * 1.9 + seed as f32 * 1.7;
    // the bell shuts quickly and opens slowly, and each shutting is a push upward
    let squeeze = (beat + beat.sin() * 0.5).sin();
    let (rx, ry) = (big * (1.0 - squeeze * 0.13), big * (0.86 + squeeze * 0.11));
    let room = (h - big * 5.0).max(0.0);
    let at = (
        x + w / 2.0 + (t * 0.17 + seed as f32 * 2.0).sin() * (w / 2.0 - big - 4.0).max(0.0),
        y + big * 1.4 + room * (0.5 + 0.5 * (t * 0.21 + seed as f32).sin()) - (beat - 0.6).sin() * 0.9,
    );
    c.glow((at.0, at.1), big * 2.0, bright, 0.2);
    let hang = big * 2.9;
    for arm in 0..7 {
        let side = (arm as f32 - 3.0) / 3.0;
        // the long thin ones are at the rim and the frills are in the middle
        let frill = side.abs() < 0.5;
        let long = hang * if frill { 0.72 } else { 0.8 + chance(seed + arm, 3) * 0.25 };
        let mut from = (at.0 + side * rx * 0.84, at.1 + ry * 0.12);
        for part in 1..=7 {
            let p = part as f32 / 7.0;
            let trail = (beat * 0.8 - p * 3.2 + side * 1.1).sin() * p * 2.8;
            let to = (at.0 + side * rx * (0.84 - p * 0.24) + trail, at.1 + ry * 0.12 + long * p);
            let wide = if frill { 2.3 * (1.0 - p) + 0.7 } else { 0.8 } * (big / 9.5).max(1.0);
            c.stroke(from, to, (wide, wide), mix(bright, dark, p * 0.8), (1.0 - p * 0.85) * if frill { 0.75 } else { 0.6 });
            from = to;
        }
    }
    c.shape((at.0 - rx - 2.0, at.1 - ry - 2.0), (at.0 + rx + 2.0, at.1 + ry), |px, py| {
        let (dx, dy) = ((px - at.0) / rx, (py - at.1) / ry);
        // the rim is scalloped
        let rim = 0.16 + 0.1 * (dx * 11.0).cos();
        let d = dx.hypot(dy.min(0.0));
        let there = ((1.0 - d) * big + 0.5).clamp(0.0, 1.0) * ((rim - dy) * ry + 0.5).clamp(0.0, 1.0);
        let shell = smooth(0.45, 1.0, d);
        let mut color = mix(mix(dark, bright, 0.25), bright, shell);
        color = mix(color, bright, smooth(0.35, 0.0, (dx * 3.4).sin().abs()) * 0.4 * smooth(0.1, 0.5, d));
        let shine = smooth(0.34, 0.1, (dx + 0.36).hypot(dy + 0.52));
        (mix(color, WHITE, shine * 0.75 + shell * 0.12), there * (0.66 + 0.34 * shell.max(shine)))
    });
}

// ---- kintsugi ----

/// a plane broken into pieces about so big. how far a point is from the nearest break, a
/// number that is that break's own
fn shards(x: f32, y: f32, (w, h): (f32, f32), whole: f32) -> (f32, f32) {
    let (cx, cy) = ((x / w).floor() as i32, (y / h).floor() as i32);
    let mut middles = [(0.0f32, 0.0f32, 0usize); 25];
    for (at, middle) in middles.iter_mut().enumerate() {
        let (i, j) = (cx + at as i32 % 5 - 2, cy + at as i32 / 5 - 2);
        let id = ((i + 512) * 1024 + j + 512) as usize;
        *middle = ((i as f32 + 0.5 + (chance(id, 1) - 0.5) * 0.95) * w, (j as f32 + 0.5 + (chance(id, 2) - 0.5) * 0.95) * h, id);
    }
    // measured as if the pieces were as wide as they are tall, so long ones stay long
    let slant = h / w;
    let gap = |m: &(f32, f32, usize)| ((m.0 - x) * slant).hypot(m.1 - y);
    let own = middles.into_iter().min_by(|a, b| gap(a).total_cmp(&gap(b))).unwrap_or_default();
    let (mut off, mut name) = (99.0f32, 0.0);
    for other in middles.iter().filter(|other| other.2 != own.2) {
        let pair = (own.2.min(other.2), own.2.max(other.2));
        // some of them never broke apart
        if chance(pair.0, pair.1) < whole {
            continue;
        }
        // half way between the two, along the slope the measure has here
        let (dx, dy) = ((other.0 - own.0) * slant * slant, other.1 - own.1);
        let far = (((own.0 + other.0) / 2.0 - x) * dx + ((own.1 + other.1) / 2.0 - y) * dy) / dx.hypot(dy).max(0.01);
        if far < off {
            off = far;
            name = chance(pair.1, pair.0);
        }
    }
    (off.max(0.0), name)
}

fn cracks(c: &mut Canvas, still: &mut Vec<[f32; 4]>, t: f32) {
    let (w, h) = (c.w, c.h);
    // the sheen of the glaze, moving as if the bowl were being turned
    c.wash(|x, y| {
        let at = (x + y * 1.4) * 0.011 - t * 0.09;
        (rgb(0x4a4263), smooth(0.6, 0.98, noise(at, y * 0.006)) * 0.22)
    });
    inlay(c, still, t, &NIGHT);
    for mote in 0..((w * h / 1500.0) as usize).min(90) {
        let run = h + 6.0;
        let y = h + 3.0 - (t * (0.8 + chance(mote, 51) * 1.8) + chance(mote, 52) * run) % run;
        let x = chance(mote, 53) * w + (t * 0.4 + mote as f32).sin() * 3.0;
        let much = ((t * (0.9 + chance(mote, 54)) + mote as f32).sin() * 0.5 + 0.5).powi(2);
        c.dot(x as i32, y as i32, rgb(0xf6dc94), much * 0.9);
    }
}

// ---- mango ----

/// who is going down with the sun
const NETIC: [&str; 7] = [
    "......  ......  .##...  ##  ......",
    "......  ......  .##...  ..  ......",
    "#####.  .####.  #####.  ##  .#####",
    "##..##  ##..##  .##...  ##  ##....",
    "##..##  ######  .##...  ##  ##....",
    "##..##  ##....  .##...  ##  ##....",
    "##..##  .#####  ..###.  ##  .#####",
];
const NETIC_WIDE: f32 = 34.0;

/// whether a place in the name is part of a letter, counted from its left and its top
fn netic(u: f32, v: f32) -> bool {
    if u < 0.0 || v < 0.0 {
        return false;
    }
    NETIC.get(v as usize).and_then(|row| row.as_bytes().get(u as usize)) == Some(&b'#')
}

/// a sunset over open water with a name standing in it, and a dolphin who has a mango
///
/// the sun and the dolphin each go along the water to wherever least is written, since a name
/// behind a paragraph is not one anybody can read
fn mango(c: &mut Canvas, still: &mut Vec<[f32; 4]>, page: (f32, f32), t: f32, zoom: f32) {
    let (w, h) = (c.w, c.h);
    let big = zoom.min(h / 92.0).min(w / 90.0).max(0.45);
    // in a small window the words are nearly all of it. the sun is made as small as the name can be
    // and still be read, a dot to a stroke, and sits low enough to be under a list
    let small = h < 120.0;
    let tall = if small { h * 0.3 } else { (h * 0.4).min(74.0 * zoom) };
    let sea = (h - tall).round();
    let r = if small { 20.0 } else { 33.0 * big };
    let foot = sea + tall * 0.36;
    // a cell only has so many dots, so the way to see more of it is for there to be more of it
    let his = big * if small { 0.86 } else { 1.36 };

    let find = |c: &Canvas, wide: f32, rows: (f32, f32), away: Option<f32>| {
        let mut best = (-1.0f32, w * 0.5);
        for n in 0..=48 {
            // the tail of one of them is a good way out behind it
            let edge = if away.is_some() { wide * 1.5 } else { wide };
            let x = edge + (w - edge - wide * if away.is_some() { 1.3 } else { 1.0 }).max(0.0) * n as f32 / 48.0;
            let shy = away.map_or(1.0, |from| if (x - from).abs() < r + wide * 0.7 { 0.35 } else { 1.0 });
            // beside the lists there is a line down the window, and nothing looks well behind it
            let much = if small || away.is_some() { 0.05 } else { 0.3 };
            let whole = if x - wide >= page.0 && x + wide <= page.1 { much } else { 0.0 };
            // of two as good, the one nearer the middle
            let score = (c.clear((x - wide, rows.0), (x + wide, rows.1)) + whole) * shy - (x / w - 0.5).abs() * 0.04;
            if score > best.0 {
                best = (score, x);
            }
        }
        best
    };
    let sky = (sea - r * 0.8, sea + 3.0);
    let body = (foot - 50.0 * his, foot);
    if still.len() != 2 {
        let sun = find(c, r, sky, None).1;
        let fish = find(c, 20.0 * his, body, Some(sun)).1;
        *still = vec![[sun, fish, t, 0.0], [sun, fish, 0.0, 0.0]];
    }
    let passed = (t - still[0][2]).clamp(0.0, 0.1);
    still[0][2] = t;
    // it is looked at again now and then, and they only go for somewhere a good deal better
    still[1][2] += passed;
    if still[1][2] > 1.5 {
        still[1][2] = 0.0;
        let best = find(c, r, sky, None);
        if c.clear((still[1][0] - r, sky.0), (still[1][0] + r, sky.1)) < (best.0 - if small { 0.05 } else { 0.3 }) * 0.75 {
            still[1][0] = best.1;
        }
        let best = find(c, 20.0 * his, body, Some(still[1][0]));
        let here = c.clear((still[1][1] - 20.0 * his, body.0), (still[1][1] + 20.0 * his, body.1));
        if here < (best.0 - 0.05) * 0.75 || (still[1][1] - still[1][0]).abs() < r {
            still[1][1] = best.1;
        }
    }
    let ease = 1.0 - (-passed * 1.3).exp();
    for at in 0..2 {
        still[0][at] += (still[1][at] - still[0][at]) * ease;
    }
    let (sun, fish) = (still[0][0], still[0][1]);

    let [night, plum, rose, ember, gold] = [0x2a1040, 0x7c2470, 0xe8457a, 0xff8038, 0xffcf52].map(rgb);
    stars(c, t, 0.3, rgb(0xffd9e8));
    // the sky, hotter toward the water, with rays that turn and long thin clouds
    c.wash(|x, y| {
        if y > sea {
            return (night, 0.0);
        }
        let up = (sea - y) / sea.max(1.0);
        let (dx, dy) = (x - sun, y - sea);
        let ray = (dy.atan2(dx) * 22.0 + t * 0.16).sin() * smooth(sea * 1.3, r, dx.hypot(dy));
        let heat = 1.0 - up * 1.25 + ray * 0.07 - (dx.abs() / w) * 0.22;
        let color = if heat < 0.45 {
            mix(plum, rose, heat / 0.45)
        } else {
            mix(rose, mix(ember, gold, 0.25), (heat - 0.45) / 0.55)
        };
        let streak = smooth(0.56, 0.74, cloud(x * 0.013 / zoom + t * 0.02, y * 0.11 / zoom));
        let color = mix(color, mix(gold, WHITE, 0.25), streak * 0.4 * smooth(0.1, 0.6, heat));
        (color, smooth(0.02, 0.85, heat) * 0.86)
    });
    c.glow((sun, sea), r * 2.1, gold, 0.55);
    // the sun, half gone, and the name standing on the water in front of it
    let unit = if small { 1.0 } else { r * 1.74 / NETIC_WIDE };
    let high = if small { 2.0 } else { unit * 1.55 };
    let sun = if small { sun.round() } else { sun };
    let name = |x: f32, y: f32| netic((x - sun) / unit + NETIC_WIDE / 2.0, y / high + 7.0);
    c.shape((sun - r - 1.0, sea - r - 1.0), (sun + r + 1.0, sea), |x, y| {
        let off = r - (x - sun).hypot(y - sea);
        let up = (sea - y) / r;
        (mix(rgb(0xff4f6d), rgb(0xffe873), smooth(0.0, 0.85, up)), (off + 0.5).clamp(0.0, 1.0))
    });
    c.shape((sun - r, sea - high * 7.0), (sun + r, sea), |x, y| {
        (rgb(0x431046), if name(x, y - sea) { 1.0 } else { 0.0 })
    });
    let bird = rgb(0x4a1748);
    for n in 0..3 {
        let run = w + 60.0;
        let x = (t * (3.0 + n as f32 * 0.7) + n as f32 * 23.0 + w * 0.3).rem_euclid(run) - 30.0;
        gull(c, (x, sea - r * 1.25 - n as f32 * 7.0 * big + (t * 0.6 + n as f32).sin() * 2.0), 8.0 * big, t + n as f32, bird, 0.85);
    }

    // the water, with all of that again in it, in pieces
    let deep = [rgb(0xf0566e), rgb(0xa8327c), rgb(0x55206e), rgb(0x1d1a52)];
    c.wash_below(sea, |x, y| {
        let down = (y - sea) / tall;
        let at = (down.max(0.0).sqrt() * 3.0).min(2.999);
        let mut color = mix(deep[at as usize], deep[at as usize + 1], at.fract());
        let size = (0.35 + down * 1.5) * zoom;
        let run = noise(x * 0.05 / size + t * 0.5, (y - sea) * 0.45 / size - t * 0.7);
        color = mix(color, rgb(0x40c4c8), smooth(0.62, 0.9, run) * 0.42 * smooth(0.05, 0.6, down));
        color = mix(color, night, smooth(0.42, 0.15, run) * 0.4);
        let sway = (y * 0.9 / big + t * 2.4).sin() * (0.6 + down * 5.0) * big;
        let off = (x + sway - sun).abs() / (r * (0.95 - down * 0.35));
        if off < 1.0 {
            let shine = smooth(0.3, 0.62, noise(x * 0.09 / zoom - t * 0.3, y * 0.75 - t * 1.4)) * (1.0 - off * off);
            let ink = name(x + sway, -(y - sea) * 1.5);
            color = mix(color, if ink { rgb(0x5a164f) } else { mix(gold, WHITE, 0.2) }, shine * if ink { 0.75 } else { 0.9 });
        }
        let edge = smooth(1.6, 0.0, y - sea) * 0.6;
        (mix(color, rgb(0xffe2a0), edge), 0.96)
    });
    dolphin(c, (fish, foot), his, t);
}

/// a dolphin standing up out of the water, very pleased with how it is going
fn dolphin(c: &mut Canvas, at: Point, big: f32, t: f32) {
    let bob = (t * 1.7).sin() * 1.4;
    let lean = (t * 1.1).sin() * 0.07;
    let p = |x: f32, up: f32| (at.0 + (x + up * lean + (up / 44.0).powi(2) * lean * 16.0) * big, at.1 - (up + bob) * big);
    let (back, side, belly, line) = (rgb(0x4f86c6), rgb(0x86bdea), rgb(0xfff1ec), rgb(0x2b3a72));
    // nothing of it is painted under the water it stands in
    let under = c.under(at.1 + 3.0 * big);
    // the spine from the water to the brow, and how thick it is there
    const SPINE: [(f32, f32, f32); 7] =
        [(-1.0, -5.0, 10.0), (-4.4, 3.0, 13.0), (-6.4, 11.0, 15.0), (-6.2, 18.0, 15.2), (-3.8, 24.4, 14.2), (0.0, 29.0, 13.2), (3.4, 31.6, 12.4)];
    let along = |c: &mut Canvas, shift: f32, more: f32, share: f32, color: Rgb| {
        for two in SPINE.windows(2) {
            let ((x0, y0, w0), (x1, y1, w1)) = (two[0], two[1]);
            c.stroke(p(x0 + shift, y0), p(x1 + shift, y1), ((w0 * share + more) * big, (w1 * share + more) * big), color, 1.0);
        }
    };
    let flap = (t * 3.1).sin() * 3.0;
    // its tail, come up out of the water behind it to see what is going on
    let wag = (t * 2.0).sin() * 1.6;
    for (more, color) in [(1.6, line), (0.0, back)] {
        c.stroke(p(-19.0, -4.0), p(-21.5, 5.0 + wag), ((3.4 + more) * big, (2.6 + more) * big), color, 1.0);
        c.leaf(p(-21.0, 4.0 + wag), p(-31.0 - more * 0.5, 10.6 + wag), (5.0 + more) * big, 0.4, (color, color), 1.0);
        c.leaf(p(-21.8, 4.0 + wag), p(-13.4 + more * 0.5, 11.6 + wag), (5.0 + more) * big, 0.4, (color, color), 1.0);
    }
    // the fin on its back, swept toward the tail
    for (more, color) in [(1.8, line), (0.0, back)] {
        c.leaf(p(-9.0, 21.0), p(-22.0 - more * 0.6, 16.2 - more * 0.4), (8.0 + more) * big, 0.2, (color, color), 1.0);
        c.leaf(p(-9.0, 17.0), p(-20.6 - more * 0.6, 15.6 - more * 0.4), (6.0 + more) * big, 0.2, (color, color), 1.0);
    }
    // a round head and a short round beak
    let head = p(2.0, 27.8);
    c.stroke(p(7.0, 25.4), p(16.0, 26.2), (10.0 * big, 7.6 * big), line, 1.0);
    c.disc(head, 11.0 * big, line, 1.0);
    along(c, 0.0, 2.0, 1.0, line);
    along(c, 0.0, 0.0, 1.0, back);
    c.disc(head, 10.0 * big, back, 1.0);
    along(c, 1.5, 0.0, 0.78, side);
    c.disc(p(3.0, 27.6), 8.8 * big, side, 1.0);
    for two in SPINE[..6].windows(2) {
        let ((x0, y0, w0), (x1, y1, w1)) = (two[0], two[1]);
        c.stroke(p(x0 + 4.6, y0 - 0.6), p(x1 + 4.6, y1 - 0.6), (w0 * 0.34 * big, w1 * 0.34 * big), belly, 1.0);
    }
    c.stroke(p(7.0, 26.0), p(15.8, 26.6), (7.6 * big, 5.6 * big), side, 1.0);
    c.stroke(p(4.4, 22.4), p(15.0, 24.4), (4.6 * big, 3.0 * big), belly, 1.0);
    // it is smiling, all the way up to the cheek
    for two in [(18.0, 26.0), (13.0, 24.6), (8.6, 24.0), (5.4, 24.8), (4.0, 26.6)].windows(2) {
        c.stroke(p(two[0].0, two[0].1), p(two[1].0, two[1].1), (1.3 * big, 1.3 * big), line, 1.0);
    }
    c.oval(p(1.0, 25.0), 2.4 * big, 1.5 * big, 0.0, rgb(0xff8fa8), 0.9);
    // its arms, held out to keep the balance
    c.leaf(p(-1.0, 16.6), p(12.6, 8.4 + flap), 7.0 * big, 0.4, (line, line), 1.0);
    c.leaf(p(-0.6, 16.3), p(11.4, 9.0 + flap), 4.8 * big, 0.4, (side, back), 1.0);
    // a big bright eye, that shuts happily once in a while and looks up when the mango does
    let (_, blink) = round(t, 5.3, 0.3);
    let (_, toss) = round(t, 9.0, 0.45);
    let up = if toss < 0.17 { (toss / 0.17 * PI).sin() } else { 0.0 };
    let eye = (6.0, 30.4);
    if blink > 0.95 {
        for two in [(3.4, 29.8), (4.8, 31.2), (7.2, 31.2), (8.6, 29.8)].windows(2) {
            c.stroke(p(two[0].0, two[0].1), p(two[1].0, two[1].1), (1.3 * big, 1.3 * big), line, 1.0);
        }
    } else {
        c.oval(p(eye.0, eye.1), 2.7 * big, 3.3 * big, 0.0, rgb(0x1c1838), 1.0);
        c.disc(p(eye.0 - 0.7, eye.1 + 1.3 + up * 0.5), 1.15 * big, WHITE, 1.0);
        c.disc(p(eye.0 + 1.0, eye.1 - 1.5 + up * 0.5), 0.6 * big, rgb(0xb9dcff), 1.0);
    }

    // the mango. every nine seconds it is thrown up, turns over once and is caught
    let sway = (t * 2.3).sin();
    let fruit = p(2.2 + sway * 1.0, 43.8 + up * 13.0);
    let turn = -0.35 + sway * 0.16 + if up > 0.0 { toss / 0.17 * TAU } else { 0.0 };
    let (sin, cos) = turn.sin_cos();
    let m = |x: f32, y: f32| (fruit.0 + (x * cos - y * sin) * big, fruit.1 + (x * sin + y * cos) * big);
    c.oval(fruit, 9.2 * big, 7.0 * big, turn, rgb(0x5a1c2c), 1.0);
    c.oval(fruit, 8.2 * big, 6.0 * big, turn, rgb(0xffa51f), 1.0);
    c.oval(m(3.4, 1.4), 4.6 * big, 3.9 * big, turn, rgb(0xf2543c), 0.75);
    c.oval(m(-3.6, -0.6), 3.8 * big, 3.8 * big, turn, rgb(0xffd23f), 0.9);
    c.oval(m(-2.6, -2.8), 2.2 * big, 1.0 * big, turn, rgb(0xfff4c4), 0.9);
    c.stroke(m(-7.4, -1.6), m(-9.6, -3.6), (1.5 * big, 1.2 * big), rgb(0x5b3a22), 1.0);
    c.leaf(m(-9.0, -3.2), m(-2.4, -9.4), 4.6 * big, 0.5, (rgb(0x2f9e4a), rgb(0x9be04f)), 1.0);

    c.whole(under);
    // the water it stands in
    for n in 0..3 {
        let (_, out) = round(t, 2.6, n as f32 / 3.0);
        c.ring((at.0 - 2.0 * big, at.1 + 1.0 * big), (10.0 + out * 13.0) * big, (2.0 + out * 2.6) * big, 1.2 * big, rgb(0xffe6d6), (1.0 - out) * 0.75);
    }
    c.oval((at.0 - 2.5 * big, at.1 + 3.6 * big), 10.5 * big, 2.0 * big, 0.0, rgb(0x7a2a78), 0.96);
    for n in 0..9 {
        let x = -13.0 + n as f32 * 2.7;
        let y = (t * 3.0 + n as f32 * 1.9).sin() * 0.8;
        c.disc((at.0 + x * big, at.1 + (1.2 + y - (n as f32 - 4.0).abs() * 0.2) * big), 1.5 * big, rgb(0xfff3ea), 0.9);
    }
}
