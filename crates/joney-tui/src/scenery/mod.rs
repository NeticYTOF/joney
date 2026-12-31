//! What moves behind the window: a small living scene to each look.
//!
//! It is painted last. In the lists it is only where nothing is written, and it fades away
//! before it gets to a word. Behind the conversation it goes on under what was said, softly,
//! and never so much of it that a word is harder to read. What lives in it - a fish, a
//! flower, a jellyfish - is given a stretch of the window for a home and stays there: words
//! go by over one that lives in the conversation, and one that lives anywhere else fades out
//! when somebody writes on it, and another finds room elsewhere.

mod canvas;
mod own;
mod scenes;

use std::sync::LazyLock;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use crate::looks::Look;
use crate::paint;
use crate::theme::Theme;
use canvas::{Canvas, Cell, block, smooth};

static BLOCKS: LazyLock<[char; 256]> = LazyLock::new(|| std::array::from_fn(|bits| block(bits as u8)));

/// which of a cell's eight blocks a character fills, when it is one that fills some
pub(crate) fn bits(symbol: &str) -> Option<u8> {
    static BITS: LazyLock<std::collections::HashMap<char, u8>> =
        LazyLock::new(|| (0..=255).map(|bits: u8| (BLOCKS[usize::from(bits)], bits)).collect());
    let mut letters = symbol.chars();
    match (letters.next(), letters.next()) {
        (Some(one), None) if one == ' ' || !one.is_ascii() => BITS.get(&one).copied(),
        _ => None,
    }
}

/// how much bigger than usual the scenery is in a window this big, so a wall of a window is
/// a big picture and not a big sheet with a small picture in the middle
fn zoom((columns, rows): (usize, usize)) -> f32 {
    (columns as f32 / 170.0).min(rows as f32 / 44.0).clamp(1.0, 2.6)
}

/// how much of the painting shows behind what was said
const UNDER: f32 = 0.5;

/// whether a word on the paper can have the painting behind it: what has a colour of its own
/// behind it already, a picture or a card or the message that is picked, keeps that
fn afloat(buf: &Buffer, x: u16, y: u16) -> bool {
    let cell = &buf[(x, y)];
    let boxed = cell.fg == Color::Indexed(0) || cell.underline_color == Color::Indexed(0);
    cell.bg == Color::Reset && !boxed && !cell.modifier.contains(Modifier::REVERSED)
}

/// how much of a colour can be behind a word that is no harder to read for it, nought to one
fn bearable(word: Color, paper: Color, color: Color) -> f32 {
    let plain = paint::contrast(word, paper);
    let least = if plain > 5.2 { (plain * 0.62).max(4.6) } else { plain * 0.88 };
    let reads = |share: f32| paint::contrast(word, paint::mix(paper, color, share)) >= least;
    if reads(1.0) {
        return 1.0;
    }
    let (mut good, mut bad) = (0.0, 1.0);
    for _ in 0..6 {
        let half = (good + bad) / 2.0;
        if reads(half) { good = half } else { bad = half }
    }
    good
}

/// let every cell be not much brighter than the ones beside it, so what is dimmed for a word is
/// a shade around the whole line and not a box behind each word of it
fn shade(share: &mut [f32], columns: usize) {
    const ASIDE: f32 = 0.07;
    const ABOVE: f32 = 0.14;
    for at in 0..share.len() {
        if at % columns > 0 {
            share[at] = share[at].min(share[at - 1] + ASIDE);
        }
        if at >= columns {
            share[at] = share[at].min(share[at - columns] + ABOVE);
        }
    }
    for at in (0..share.len()).rev() {
        if at % columns + 1 < columns {
            share[at] = share[at].min(share[at + 1] + ASIDE);
        }
        if at + columns < share.len() {
            share[at] = share[at].min(share[at + columns] + ABOVE);
        }
    }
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
    look: Option<Look>,
    size: (usize, usize),
    homes: Vec<Home>,
    born: usize,
    then: f32,
    /// what was free when room was last looked for, so it is not looked for again in vain
    searched: Vec<bool>,
    /// what was free last frame, and for how long it has been just that
    lately: Vec<bool>,
    quiet: f32,
    /// what the terminal was last given
    sent: Vec<Option<Cell>>,
    /// how much of the painting each cell was given last frame, for the sake of the words near it
    shaded: Vec<f32>,
    /// what a scene worked out once and only has to light from then on
    still: Vec<[f32; 4]>,
    /// from where to where the conversation is, in dots
    page: (f32, f32),
}

/// a cell with nothing on it that is not inside a box, which marks its own cells
fn bare(buf: &Buffer, x: u16, y: u16) -> bool {
    let cell = &buf[(x, y)];
    cell.symbol() == " " && cell.bg == Color::Reset && cell.fg != Color::Indexed(0) && cell.modifier.is_empty()
}

/// whether a cell is part of a drawn line, which is what a light can run along
fn line(symbol: &str) -> bool {
    symbol
        .chars()
        .next()
        .is_some_and(|c| ('\u{2500}'..='\u{257f}').contains(&c) || matches!(c, '\u{25c6}' | '\u{2727}' | '\u{2218}'))
}

/// how far every cell is from the nearest word, in columns, a row being two of them
fn survey(buf: &Buffer, area: Rect) -> Vec<f32> {
    let (w, h) = (area.width as usize, area.height as usize);
    let mut far = vec![99.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let at = (area.x + x as u16, area.y + y as u16);
            let cell = &buf[at];
            if !bare(buf, at.0, at.1) && !line(cell.symbol()) {
                far[y * w + x] = 0.0;
            }
        }
    }
    let step = |far: &mut Vec<f32>, at: usize, from: usize, cost: f32| {
        if far[from] + cost < far[at] {
            far[at] = far[from] + cost;
        }
    };
    for y in 0..h {
        for x in 0..w {
            let at = y * w + x;
            if x > 0 {
                step(&mut far, at, at - 1, 1.0);
            }
            if y > 0 {
                step(&mut far, at, at - w, 2.0);
                if x > 0 {
                    step(&mut far, at, at - w - 1, 2.3);
                }
                if x + 1 < w {
                    step(&mut far, at, at - w + 1, 2.3);
                }
            }
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let at = y * w + x;
            if x + 1 < w {
                step(&mut far, at, at + 1, 1.0);
            }
            if y + 1 < h {
                step(&mut far, at, at + w, 2.0);
                if x > 0 {
                    step(&mut far, at, at + w - 1, 2.3);
                }
                if x + 1 < w {
                    step(&mut far, at, at + w + 1, 2.3);
                }
            }
        }
    }
    far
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
    pub(crate) fn begin(born: usize) -> Self {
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

    /// paint the look's scene wherever the window has nothing to say, and behind what is said
    /// on the `page`
    ///
    /// `shown` is how much of it has arrived, nought to one: it comes up out of the paper
    /// when a look is first put on. `clock` is the time things come and go by, which runs on
    /// while the scene holds still, and is nothing when there will be no next frame
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(&mut self, buf: &mut Buffer, theme: &Theme, area: Rect, page: Rect, seconds: f32, shown: f32, clock: Option<f32>) {
        let area = area.intersection(buf.area);
        if area.width < 3 || area.height < 3 {
            return;
        }
        let size = (area.width as usize, area.height as usize);
        let look = theme.look();
        // a still picture is a whole one: everything in it has already arrived
        let mut passed = clock.map_or(1000.0, |clock| (clock - self.then).clamp(0.0, 0.1));
        let same = self.size == size && self.look == Some(look);
        if !same || clock.is_none() {
            let still = if same { std::mem::take(&mut self.still) } else { Vec::new() };
            let born = if clock.is_some() { self.born } else { 0 };
            *self = Self { look: Some(look), size, still, born, ..Self::default() };
            passed = 1000.0;
        }
        self.then = clock.unwrap_or(seconds);

        let far = survey(buf, area);
        let mut open = vec![0.0; far.len()];
        let mut clear = vec![false; far.len()];
        let mut free = vec![false; far.len()];
        let mut under = vec![false; far.len()];
        for (at, far) in far.iter().enumerate() {
            let (x, y) = (area.x + (at % size.0) as u16, area.y + (at / size.0) as u16);
            // a painting goes on past a drawn line, though none of it is put on the line
            open[at] = smooth(2.5, 6.5, *far);
            let blank = bare(buf, x, y);
            clear[at] = open[at] > 0.0 && (blank || (buf[(x, y)].bg == Color::Reset && line(buf[(x, y)].symbol())));
            free[at] = blank && *far >= 3.5;
            if page.contains((x, y).into()) && afloat(buf, x, y) {
                under[at] = true;
                clear[at] = true;
                open[at] = UNDER + (1.0 - UNDER) * open[at];
            }
        }
        let paper = match theme.paper() {
            Color::Rgb(r, g, b) => [r, g, b].map(|part| f32::from(part) / 255.0),
            _ => canvas::rgb(if look.recipe().light { 0xffffff } else { 0 }),
        };
        self.settle(&free, &under, scenes::room(look.recipe().scene, zoom(size)), passed);
        let left = f32::from(page.x.saturating_sub(area.x)) * 2.0;
        self.page = (left, left + f32::from(page.width) * 2.0);
        let mut canvas = Canvas::new(size, paper, &open);
        scenes::paint(&mut canvas, self, look.recipe().scene, seconds);

        self.sent.resize(size.0 * size.1, None);
        canvas::share(&mut self.sent, size.0, 8_000, |first, sent| {
            for (at, sent) in sent.iter_mut().enumerate() {
                let at = first + at;
                let now = if clear[at] { canvas.cell(at % size.0, at / size.0, theme.coarse, shown) } else { None };
                // what nobody could tell from the last frame is left as it was
                if !matches!((&now, &*sent), (Some(new), Some(old)) if new.like(old)) {
                    *sent = now;
                }
            }
        });
        let color = |[r, g, b]: [u8; 3]| Color::Rgb(r, g, b);
        let place = |at: usize| (area.x + (at % size.0) as u16, area.y + (at / size.0) as u16);
        // the one colour a cell comes to, where it cannot be painted because it is written on
        let flat = |now: &Cell| {
            let under = now.ground.map_or(theme.paper(), color);
            paint::mix(under, color(now.ink), now.bits.count_ones() as f32 / 8.0)
        };
        let mut share = vec![1.0f32; self.sent.len()];
        for (at, now) in self.sent.iter().enumerate() {
            let cell = &buf[place(at)];
            if let Some(now) = now
                && cell.symbol() != " "
                && !line(cell.symbol())
            {
                share[at] = bearable(cell.fg, theme.paper(), flat(now));
            }
        }
        shade(&mut share, size.0);
        // it gets darker at once, since a word has to be read, and lighter only slowly and when it
        // is worth it, or every wave that went by would make the words blink
        self.shaded.resize(share.len(), 1.0);
        let ease = 1.0 - (-passed * 0.8).exp();
        for (had, share) in self.shaded.iter_mut().zip(&share) {
            if share < had || passed > 100.0 {
                *had = *share;
            } else if share - *had > 0.08 {
                *had += (share - *had) * ease;
            }
        }
        for (at, now) in self.sent.iter().enumerate() {
            let Some(now) = now else { continue };
            let dim = |color: Color| if self.shaded[at] < 1.0 { paint::mix(theme.paper(), color, self.shaded[at]) } else { color };
            let cell = &mut buf[place(at)];
            if cell.symbol() != " " {
                // a drawn line crosses the painting instead of cutting it in two
                cell.set_bg(dim(flat(now)));
                continue;
            }
            cell.set_char(BLOCKS[usize::from(now.bits)]).set_fg(dim(color(now.ink)));
            if let Some(ground) = now.ground {
                cell.set_bg(dim(color(ground)));
            }
        }
    }
}

/// a light that crosses the window from corner to corner, catching every line it passes and
/// the row the keys are on
pub(crate) fn gleam(buf: &mut Buffer, theme: &Theme, area: Rect, seconds: f32) {
    let area = area.intersection(buf.area);
    let light = theme.look().recipe().light;
    let accent = theme.color(crate::theme::Token::Accent);
    let bright = paint::mix(theme.pigment(0.0), Color::Rgb(255, 255, 255), if light { 0.4 } else { 0.7 });
    // a row is about two columns tall, so the band of light runs at a slant
    let across = f32::from(area.width) + f32::from(area.height) * 2.0;
    let at = (seconds * 40.0) % (across + 200.0) - 30.0;
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let far = (f32::from(x - area.x) + f32::from(y - area.y) * 2.0 - at).abs();
            if far >= 22.0 {
                continue;
            }
            let cell = &mut buf[(x, y)];
            if cell.bg == accent {
                let much = if light { 0.12 } else { 0.4 };
                cell.bg = paint::mix(accent, Color::Rgb(255, 255, 255), smooth(22.0, 0.0, far) * much);
            } else if cell.bg == Color::Reset && line(cell.symbol()) {
                cell.fg = paint::mix(cell.fg, bright, smooth(22.0, 0.0, far) * 0.85);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Token;
    use ratatui::style::Style;

    fn paint(look: Look, area: Rect, seconds: f32) -> Buffer {
        let mut buf = Buffer::empty(area);
        buf.set_string(10, 25, "hello there", Style::default());
        World::default().draw(&mut buf, &Theme::of(look), area, Rect::ZERO, seconds, 1.0, None);
        buf
    }

    #[test]
    fn every_look_has_something_to_see_that_moves_and_keeps_clear_of_words() {
        let area = Rect::new(0, 0, 100, 30);
        for look in Look::ALL {
            let (first, later) = (paint(look, area, 1.0), paint(look, area, 2.7));
            let painted = |buf: &Buffer| {
                buf.content.iter().filter(|cell| cell.symbol() != " " || cell.bg != Color::Reset).count()
            };
            assert!(painted(&first) > 60, "{} drew {}", look.name(), painted(&first));
            assert_ne!(first, later, "{} stands still", look.name());
            for y in 24..=26 {
                for x in 9..22 {
                    let cell = &first[(x, y)];
                    let word = y == 25 && (10..21).contains(&x);
                    assert_eq!(cell.bg, Color::Reset, "{} at {x},{y}", look.name());
                    assert!(word || cell.symbol() == " ", "{} at {x},{y}", look.name());
                }
            }
        }
    }

    #[test]
    fn what_lives_somewhere_stays_there_until_it_is_written_on() {
        let area = Rect::new(0, 0, 100, 30);
        let theme = Theme::of(Look::Koi);
        let mut world = World::default();
        let mut frame = |at: f32, words: Option<(u16, u16)>| {
            let mut buf = Buffer::empty(area);
            if let Some((x, y)) = words {
                buf.set_string(x, y, "a word", Style::default());
            }
            world.draw(&mut buf, &theme, area, Rect::ZERO, at, 1.0, Some(at));
            world.homes.iter().map(|home| (home.seed, home.patch, home.leaving)).collect::<Vec<_>>()
        };
        let first = frame(1.0, None);
        assert!(!first.is_empty());
        assert_eq!(frame(1.016, None), first);
        let home = first[0].1;
        let inside = ((home.x + home.w / 2.0) as u16 / 2, (home.y + home.h / 2.0) as u16 / 4);
        let after = frame(1.032, Some(inside));
        assert!(after.iter().any(|(seed, _, leaving)| *seed == first[0].0 && *leaving), "{after:?}");
        for step in 0..40 {
            frame(1.05 + step as f32 * 0.016, Some(inside));
        }
        assert!(frame(1.8, Some(inside)).iter().all(|(seed, ..)| *seed != first[0].0));
    }

    /// a page of talk with the whole of a scene behind it
    fn talk(look: Look, at: f32, world: &mut World, scrolled: u16) -> (Buffer, Buffer) {
        let area = Rect::new(0, 0, 100, 30);
        let theme = Theme::of(look);
        let mut buf = Buffer::empty(area);
        for y in 0..30 {
            let ink = theme.style([Token::Text, Token::Muted, Token::Faint][usize::from(y + scrolled) % 3]);
            buf.set_string(2, y, "what somebody said, and then what somebody else had to say about it all", ink);
        }
        let plain = buf.clone();
        world.draw(&mut buf, &theme, area, area, at, 1.0, Some(at));
        (plain, buf)
    }

    #[test]
    fn a_scene_goes_on_behind_what_was_said_and_every_word_still_reads() {
        for look in Look::ALL {
            let paper = Theme::of(look).paper();
            let (plain, seen) = talk(look, 6.0, &mut World::default(), 0);
            let mut behind = 0;
            for (was, is) in plain.content.iter().zip(&seen.content).filter(|(was, _)| was.symbol() != " ") {
                assert_eq!((was.symbol(), was.fg), (is.symbol(), is.fg), "{}", look.name());
                if is.bg != Color::Reset {
                    behind += 1;
                    let (before, after) = (paint::contrast(was.fg, paper), paint::contrast(is.fg, is.bg));
                    assert!(after >= 4.5 || after >= before * 0.85, "{} {before} {after}", look.name());
                }
            }
            assert!(behind > 20, "{} is behind {behind} letters", look.name());
        }
    }

    #[test]
    fn what_lives_in_the_conversation_stays_while_it_is_scrolled() {
        let mut world = World::default();
        talk(Look::Koi, 1.0, &mut world, 0);
        let seeds = |world: &World| world.homes.iter().map(|home| (home.seed, home.leaving)).collect::<Vec<_>>();
        let first = seeds(&world);
        assert!(!first.is_empty());
        for step in 1..60 {
            talk(Look::Koi, 1.0 + f32::from(step) * 0.016, &mut world, step);
        }
        assert_eq!(seeds(&world)[..first.len()], first);
    }

    #[test]
    fn nothing_moves_in_while_a_page_is_scrolled() {
        let area = Rect::new(0, 0, 100, 30);
        let theme = Theme::of(Look::Creme);
        let mut world = World::default();
        let mut at = 1.0;
        let mut frame = |world: &mut World, row: u16| {
            let mut buf = Buffer::empty(area);
            buf.set_string(4, row, "a line of a page that goes by and is as wide as all of this window is, or near to it", Style::default());
            at += 0.016;
            world.draw(&mut buf, &theme, area, Rect::ZERO, 1.0, 1.0, Some(at));
        };
        frame(&mut world, 0);
        let born = world.born;
        for row in 0..60 {
            frame(&mut world, 5 + row % 20);
        }
        assert_eq!(world.born, born);
        for _ in 0..40 {
            frame(&mut world, 15);
        }
        assert!(world.born > born, "and when it stops they come back");
    }

    #[test]
    fn a_small_window_has_a_fish_in_it_and_a_big_one_has_its_moon_in_the_sky() {
        let homes = |look: Look, w: u16, h: u16| {
            let area = Rect::new(0, 0, w, h);
            let mut world = World::default();
            world.draw(&mut Buffer::empty(area), &Theme::of(look), area, Rect::ZERO, 1.0, 1.0, None);
            world.homes
        };
        assert!(!homes(Look::Koi, 24, 14).is_empty());
        for (w, h) in [(80, 24), (130, 36), (200, 50), (400, 110)] {
            let sky = homes(Look::Tide, w, h);
            assert_eq!(sky.len(), 1, "{w}x{h}");
            assert!(sky[0].patch.y + sky[0].patch.h <= f32::from(h) * 4.0 * 0.67, "{w}x{h}: {:?}", sky[0].patch);
        }
    }

    #[test]
    fn the_name_in_the_sunset_goes_where_nobody_has_written_and_so_does_the_dolphin() {
        let theme = Theme::of(Look::Mango);
        let area = Rect::new(0, 0, 140, 40);
        for (words, free) in [(0u16, 70u16..140), (70, 0..70)] {
            let mut buf = Buffer::empty(area);
            for y in 0..40 {
                buf.set_string(words, y, "x".repeat(68), theme.style(Token::Text));
            }
            let mut world = World::default();
            world.draw(&mut buf, &theme, area, area, 1.0, 1.0, None);
            let [sun, fish, ..] = world.still[0].map(|x| (x / 2.0) as u16);
            assert!(free.contains(&sun), "the sun is at {sun} and not in {free:?}");
            assert!(free.contains(&fish) || fish.abs_diff(sun) > 20, "it is at {fish}, over the name at {sun}");
            // the letters are darker than the sun they stand in, and there are a good many of them
            let dark = |cell: &ratatui::buffer::Cell| {
                [cell.fg, cell.bg].iter().any(|color| matches!(color, Color::Rgb(r, g, b) if r.abs_diff(0x43) < 6 && g.abs_diff(0x10) < 6 && b.abs_diff(0x46) < 6))
            };
            assert!(buf.content.iter().filter(|cell| dark(cell)).count() > 30);
        }
    }

    #[test]
    fn a_line_of_words_has_one_shade_around_it_and_does_not_blink_as_the_scene_goes_by() {
        let area = Rect::new(0, 0, 140, 40);
        let bright = |color: Color| match color {
            Color::Rgb(r, g, b) => (f32::from(r) + f32::from(g) + f32::from(b)) / 3.0,
            _ => 0.0,
        };
        let theme = Theme::of(Look::Mango);
        let mut world = World::default();
        let mut last: Option<Buffer> = None;
        for frame in 0..90 {
            let mut buf = Buffer::empty(area);
            for y in [18, 19, 20, 21, 22, 23] {
                buf.set_string(30, y, "sending the new build in a sec, and then some of the rest of it too", theme.style(Token::Muted));
            }
            let seconds = 3.0 + frame as f32 / 30.0;
            world.draw(&mut buf, &theme, area, area, seconds, 1.0, Some(seconds));
            for y in 19..23 {
                for x in 31..90 {
                    // a gap between two words is no brighter than they are, give or take the scene
                    let [a, b] = [x, x + 1].map(|x| bright(buf[(x, y)].bg));
                    assert!((a - b).abs() < 26.0, "a box at {x},{y}: {a} and {b}");
                    if let Some(last) = last.as_ref().filter(|_| frame > 45 && buf[(x, y)].symbol().is_ascii()) {
                        let was = bright(last[(x, y)].bg);
                        assert!((was - a).abs() < 14.0, "{x},{y} went from {was} to {a}");
                    }
                }
            }
            last = Some(buf);
        }
    }

    #[test]
    fn every_way_of_filling_a_cell_has_a_character_of_its_own() {
        let all: std::collections::BTreeSet<char> = (0..=255).map(block).collect();
        assert_eq!(all.len(), 256);
        assert_eq!(block(0x04), '\u{1cd00}');
        assert_eq!(block(0xfe), '\u{1cde5}');
    }

    #[test]
    fn a_terminal_without_small_blocks_is_only_given_the_old_ones() {
        let area = Rect::new(0, 0, 100, 30);
        for look in Look::ALL {
            let mut theme = Theme::of(look);
            theme.coarse = true;
            let mut buf = Buffer::empty(area);
            World::default().draw(&mut buf, &theme, area, Rect::ZERO, 1.0, 1.0, None);
            for cell in &buf.content {
                let glyph = cell.symbol().chars().next().unwrap_or(' ');
                assert!(glyph == ' ' || ('\u{2580}'..='\u{259f}').contains(&glyph), "{} {glyph:?}", look.name());
            }
        }
    }

    #[test]
    fn any_size_of_window_is_safe() {
        for look in Look::ALL {
            for (w, h) in [(1u16, 1u16), (3, 3), (40, 12), (260, 70)] {
                let area = Rect::new(0, 0, w, h);
                let mut buf = Buffer::empty(area);
                World::default().draw(&mut buf, &Theme::of(look), area, area, 1234.5, 1.0, None);
                gleam(&mut buf, &Theme::of(look), area, 1234.5);
            }
        }
    }
}
