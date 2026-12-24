//! What moves behind the window in the themes joney shares with janem. This is
//! janem's scenery, brought over: the same scenes, drawn and moved by the same code.
//!
//! In joney it is painted first, over the whole window, and the bubbles and panels
//! go on top as tinted glass. What lives in a scene is given a stretch of the window
//! for a home and stays there while words go by over it.

mod canvas;
mod scenes;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

use crate::color::Rgb;
use canvas::{Canvas, Cell, smooth};

/// Which scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    Garden,
    Veins,
    Seigaiha,
    Petals,
    Bamboo,
    Hills,
    Pond,
    Ocean,
    Rainfall,
    Curtains,
    Glow,
    Cracks,
    Mango,
}

/// how open the conversation is where something is written on it: less than where nothing is
const UNDER: f32 = 0.5;

/// how much bigger than usual the scenery is in a window this big, so a wall of a window is
/// a big picture and not a big sheet with a small picture in the middle
fn zoom((columns, rows): (usize, usize)) -> f32 {
    (columns as f32 / 170.0).min(rows as f32 / 44.0).clamp(1.0, 2.6)
}

/// an empty stretch of the window, in dots
#[derive(Debug, Clone, Copy, PartialEq)]
struct Patch {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// the room a scene wants for each thing in it, in cells, and how many there may be
#[derive(Debug, Clone, Copy)]
struct Room {
    least: (usize, usize),
    most: (usize, usize),
    count: usize,
    /// how much of the window, from the top, is theirs: a moon does not hang in the sea
    down: f32,
}

/// somewhere something lives
#[derive(Debug, Clone)]
struct Home {
    patch: Patch,
    /// what makes this one unlike the next
    seed: usize,
    /// which of a scene's places it has taken: no two at once have the same one
    slot: usize,
    /// how much of it is there, and whether it is on its way out
    here: f32,
    leaving: bool,
}

/// what the scenery remembers from one frame to the next
#[derive(Debug, Default)]
pub struct World {
    scene: Option<Scene>,
    size: (usize, usize),
    homes: Vec<Home>,
    born: usize,
    then: f32,
    /// what was free when room was last looked for, so it is not looked for again in vain
    searched: Vec<bool>,
    /// what was free last frame, and for how long it has been just that
    lately: Vec<bool>,
    quiet: f32,
    /// what each cell was last given
    sent: Vec<Option<Cell>>,
    /// what a scene worked out once and only has to light from then on
    still: Vec<[f32; 4]>,
    /// from where to where the conversation is, in dots
    page: (f32, f32),
}

/// What a frame of the scenery needs to know.
pub struct Frame<'a> {
    pub scene: Scene,
    pub paper: Rgb,
    /// for a terminal that has no character for a small block
    pub coarse: bool,
    /// the conversation
    pub page: Rect,
    /// where something is written or drawn over it
    pub words: &'a [Rect],
    pub seconds: f32,
    /// how much of it has arrived, nought to one
    pub shown: f32,
    /// the time things come and go by, or nothing when there will be no next frame
    pub clock: Option<f32>,
}

/// how far a cell is from the nearest word, in columns, a row being two of them
fn away(words: &[Rect], x: u16, y: u16) -> f32 {
    let gap = |at: u16, from: u16, to: u16| if at < from { from - at } else { (at + 1).saturating_sub(to) };
    words.iter().map(|r| gap(x, r.left(), r.right()) + gap(y, r.top(), r.bottom()) * 2).min().unwrap_or(99).into()
}

/// the biggest empty stretch, no bigger than a scene has use for
fn roomiest(free: &[bool], (columns, rows): (usize, usize), room: Room) -> Option<(usize, usize, usize, usize)> {
    let mut heights = vec![0usize; columns];
    let mut best = None;
    let mut most = 0;
    for row in 0..(rows as f32 * room.down) as usize {
        for (x, height) in heights.iter_mut().enumerate() {
            *height = if free[row * columns + x] { *height + 1 } else { 0 };
        }
        for left in 0..columns {
            let mut low = room.most.1;
            for (w, height) in heights[left..].iter().take(room.most.0).enumerate() {
                low = low.min(*height);
                if low < room.least.1 {
                    break;
                }
                let w = w + 1;
                // of two the same size the lower one, where a thing can stand on the ground
                if w >= room.least.0 && w * low >= most {
                    most = w * low;
                    best = Some((left, row + 1 - low, w, low));
                }
            }
        }
    }
    best
}

/// a place in the conversation, where the emptier the better but not only the emptiest, or
/// everything would live in the same corner
fn among(open: &[bool], blank: &[bool], (columns, rows): (usize, usize), room: Room, seed: usize) -> Option<(usize, usize, usize, usize)> {
    // how many of the cells above and to the left are so, which makes any rectangle four sums
    let sums = |of: &[bool]| {
        let mut sums = vec![0usize; (columns + 1) * (rows + 1)];
        for y in 0..rows {
            let mut line = 0;
            for x in 0..columns {
                line += usize::from(of[y * columns + x]);
                sums[(y + 1) * (columns + 1) + x + 1] = sums[y * (columns + 1) + x + 1] + line;
            }
        }
        sums
    };
    let (open, blank) = (sums(open), sums(blank));
    let count = |of: &[usize], x: usize, y: usize, w: usize, h: usize| {
        let at = |x: usize, y: usize| of[y * (columns + 1) + x];
        at(x + w, y + h) + at(x, y) - at(x + w, y) - at(x, y + h)
    };
    let deep = (rows as f32 * room.down) as usize;
    // as big as it likes to be, and then smaller until there is somewhere to put it
    for size in [1.0, 0.75, 0.5, 0.0f32] {
        let part = |least: usize, most: usize| least + ((most.max(least) - least) as f32 * size) as usize;
        let (w, h) = (part(room.least.0, room.most.0), part(room.least.1, room.most.1));
        let mut best = None;
        for y in 0..(deep + 1).saturating_sub(h) {
            for x in (0..(columns + 1).saturating_sub(w)).step_by(2) {
                if count(&open, x, y, w, h) == w * h {
                    let empty = count(&blank, x, y, w, h) as f32 / (w * h) as f32;
                    let score = empty * 0.6 + canvas::chance(y * columns + x, seed + 77);
                    if best.is_none_or(|(most, _)| score > most) {
                        best = Some((score, (x, y, w, h)));
                    }
                }
            }
        }
        if let Some((_, place)) = best {
            return Some(place);
        }
    }
    None
}

impl World {
    /// a world whose first inhabitants are these ones and not the usual ones
    pub fn begin(born: usize) -> Self {
        Self { born, ..Self::default() }
    }

    /// see that everything still has its room, and find some for what has not
    ///
    /// `free` is where nothing is written, and `page` where it does not matter if it is
    fn settle(&mut self, free: &[bool], page: &[bool], room: Room, passed: f32) {
        let columns = self.size.0;
        let cells = |patch: &Patch| {
            let (x, y) = (patch.x as usize / 2, patch.y as usize / 4);
            (x, y, patch.w as usize / 2, patch.h as usize / 4)
        };
        for home in &mut self.homes {
            let (x, y, w, h) = cells(&home.patch);
            home.leaving |= !(y..y + h).all(|row| (row * columns + x..row * columns + x + w).all(|at| free[at] || page[at]));
            let toward = if home.leaving { -passed / 0.35 } else { passed / 0.9 };
            home.here = (home.here + toward).clamp(0.0, 1.0);
        }
        self.homes.retain(|home| !home.leaving || home.here > 0.0);
        // while a page is being scrolled nothing new moves in, or the window would be full of
        // things that come up only to go away again
        if self.lately == free {
            self.quiet += passed;
        } else {
            self.lately = free.to_vec();
            self.quiet = if passed > 100.0 { passed } else { 0.0 };
        }
        if self.searched == free || self.quiet < 0.35 {
            return;
        }
        let mut left = free.to_vec();
        let mut talk = page.to_vec();
        for home in &self.homes {
            let (x, y, w, h) = cells(&home.patch);
            for row in y.saturating_sub(1)..(y + h + 1).min(self.size.1) {
                let there = row * columns + x.saturating_sub(2)..row * columns + (x + w + 2).min(columns);
                left[there.clone()].fill(false);
                talk[there].fill(false);
            }
        }
        while self.homes.len() < room.count {
            // about half of them live in the conversation, and the rest where nobody writes
            let inside = |home: &Home| {
                let (x, y, w, h) = cells(&home.patch);
                page[(y + h / 2) * columns + x + w / 2]
            };
            let in_page = self.homes.iter().filter(|home| inside(home)).count();
            let place = (in_page * 2 < room.count)
                .then(|| among(&talk, free, self.size, room, self.born))
                .flatten()
                .or_else(|| roomiest(&left, self.size, room));
            let Some((x, y, w, h)) = place else {
                self.searched = free.to_vec();
                break;
            };
            for row in y.saturating_sub(1)..(y + h + 1).min(self.size.1) {
                let there = row * columns + x.saturating_sub(2)..row * columns + (x + w + 2).min(columns);
                left[there.clone()].fill(false);
                talk[there].fill(false);
            }
            let patch = Patch { x: x as f32 * 2.0, y: y as f32 * 4.0, w: w as f32 * 2.0, h: h as f32 * 4.0 };
            let slot = (0..room.count).find(|slot| self.homes.iter().all(|home| home.slot != *slot)).unwrap_or(0);
            self.homes.push(Home { patch, seed: self.born, slot, here: if passed > 100.0 { 1.0 } else { 0.0 }, leaving: false });
            self.born += 1;
        }
    }

    /// paint a scene over the whole of an area
    pub fn draw(&mut self, buf: &mut Buffer, area: Rect, frame: &Frame) {
        let area = area.intersection(buf.area);
        if area.width < 3 || area.height < 3 {
            return;
        }
        let size = (area.width as usize, area.height as usize);
        // a still picture is a whole one: everything in it has already arrived
        let mut passed = frame.clock.map_or(1000.0, |clock| (clock - self.then).clamp(0.0, 0.1));
        let same = self.size == size && self.scene == Some(frame.scene);
        if !same || frame.clock.is_none() {
            let still = if same { std::mem::take(&mut self.still) } else { Vec::new() };
            *self = Self { scene: Some(frame.scene), size, still, born: self.born, ..Self::default() };
            passed = 1000.0;
        }
        self.then = frame.clock.unwrap_or(frame.seconds);

        let mut open = vec![0.0; size.0 * size.1];
        let mut free = vec![false; open.len()];
        let mut under = vec![false; open.len()];
        for at in 0..open.len() {
            let (x, y) = (area.x + (at % size.0) as u16, area.y + (at / size.0) as u16);
            let far = away(frame.words, x, y);
            open[at] = smooth(2.5, 6.5, far);
            free[at] = far >= 3.5;
            if frame.page.contains((x, y).into()) {
                under[at] = true;
                open[at] = UNDER + (1.0 - UNDER) * open[at];
            }
        }
        self.settle(&free, &under, scenes::room(frame.scene, zoom(size)), passed);
        let left = f32::from(frame.page.x.saturating_sub(area.x)) * 2.0;
        self.page = (left, left + f32::from(frame.page.width) * 2.0);
        let paper = [frame.paper.0 / 255.0, frame.paper.1 / 255.0, frame.paper.2 / 255.0];
        let mut canvas = Canvas::new(size, paper, open);
        scenes::paint(&mut canvas, self, frame.scene, frame.seconds);

        self.sent.resize(size.0 * size.1, None);
        canvas::share(&mut self.sent, size.0, 8_000, |first, sent| {
            for (at, sent) in sent.iter_mut().enumerate() {
                let at = first + at;
                let now = canvas.cell(at % size.0, at / size.0, frame.coarse, frame.shown);
                // what nobody could tell from the last frame is left as it was
                if !matches!((&now, &*sent), (Some(new), Some(old)) if new.like(old)) {
                    *sent = now;
                }
            }
        });
        let color = |[r, g, b]: [u8; 3]| Color::Rgb(r, g, b);
        for (at, now) in self.sent.iter().enumerate() {
            let cell = &mut buf[(area.x + (at % size.0) as u16, area.y + (at / size.0) as u16)];
            cell.reset();
            let paper = frame.paper.into();
            match now {
                Some(now) => {
                    cell.set_char(crate::wallpaper::block(now.bits)).set_fg(color(now.ink)).set_bg(now.ground.map_or(paper, color));
                }
                None => {
                    cell.set_fg(paper).set_bg(paper);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Scene; 13] = [
        Scene::Garden, Scene::Veins, Scene::Seigaiha, Scene::Petals, Scene::Bamboo, Scene::Hills, Scene::Pond,
        Scene::Ocean, Scene::Rainfall, Scene::Curtains, Scene::Glow, Scene::Cracks, Scene::Mango,
    ];

    fn paint(world: &mut World, scene: Scene, (w, h): (u16, u16), seconds: f32, words: &[Rect]) -> Buffer {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        let paper = Rgb(20.0, 20.0, 30.0);
        world.draw(&mut buf, area, &Frame { scene, paper, coarse: false, page: area, words, seconds, shown: 1.0, clock: Some(seconds) });
        buf
    }

    #[test]
    fn every_scene_paints_something_and_it_moves() {
        for scene in ALL {
            let mut world = World::default();
            let a = paint(&mut world, scene, (110, 36), 50.0, &[]);
            assert!(a.content.iter().filter(|c| c.symbol() != " ").count() > 80, "{scene:?} is empty");
            assert!(a != paint(&mut world, scene, (110, 36), 50.5, &[]), "{scene:?} stands still");
        }
    }

    #[test]
    fn any_window_and_any_time_is_safe() {
        for scene in ALL {
            for size in [(1, 1), (3, 3), (4, 60), (34, 9), (220, 64)] {
                let mut world = World::default();
                for t in [0.0, 7.3, 3599.0] {
                    paint(&mut world, scene, size, t, &[Rect::new(2, 2, 30, 3)]);
                }
            }
        }
    }

    #[test]
    fn what_lives_in_the_conversation_stays_while_it_is_scrolled() {
        let mut world = World::default();
        paint(&mut world, Scene::Pond, (110, 36), 50.0, &[Rect::new(2, 2, 40, 4)]);
        let homes: Vec<Patch> = world.homes.iter().map(|h| h.patch).collect();
        assert!(!homes.is_empty());
        paint(&mut world, Scene::Pond, (110, 36), 50.1, &[Rect::new(2, 9, 60, 4)]);
        assert_eq!(homes, world.homes.iter().map(|h| h.patch).collect::<Vec<_>>());
    }
}
