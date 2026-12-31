//! For a terminal in a web page: the one in the Claude app, in VS Code and in others.
//!
//! Such a terminal draws every character in every pair of colours once and keeps the
//! picture on a sheet. The sheet has an end. Past it the terminal rearranges what it has,
//! which is slow, and it then shows the wrong pictures: an `f` goes missing from a name, and
//! bits of fish are left all over the window. A moving scene gets there in seconds.
//!
//! So here a look has a set of shades of its own, picked from its scene, and everything is
//! drawn in the nearest of them. That puts an end to how many pairs there can be. They are
//! counted all the same, and before there are too many the terminal is asked for a paper one
//! shade away from the one it has, which makes it start a new sheet.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

use crate::looks::Look;
use crate::paint;
use crate::scenery::{World, bits};
use crate::theme::{Theme, Token};

/// How many pictures there may be. A sheet has room for about twenty thousand small ones,
/// or seven thousand on a screen with twice the dots.
const MOST: usize = 6000;
/// How many shades are picked from a look's scene, besides the ones its words are in.
const SHADES: usize = 48;
/// The quarters of a cell, by which of them are lit: upper left, upper right, lower left,
/// lower right.
const QUARTERS: [&str; 16] = [
    " ", "\u{2598}", "\u{259d}", "\u{2580}", "\u{2596}", "\u{258c}", "\u{259e}", "\u{259b}", "\u{2597}", "\u{259a}", "\u{2590}",
    "\u{259c}", "\u{2584}", "\u{2599}", "\u{259f}", "\u{2588}",
];

type Rgb = (u8, u8, u8);

#[derive(Default)]
pub struct Sheet {
    look: Option<Look>,
    shades: Vec<Rgb>,
    /// The nearest shade to a colour that has been asked about.
    nearest: HashMap<Rgb, Rgb>,
    known: HashSet<u64>,
    hash: RandomState,
    /// Which of the two papers is worn.
    turn: bool,
}

impl Sheet {
    /// Draw a frame in the look's shades, all but the photos in it, and say whether it
    /// needs a new sheet.
    pub fn fit(&mut self, buf: &mut Buffer, theme: &Theme, photos: &[Rect]) -> bool {
        if self.look != Some(theme.look()) {
            // the paper is another one, so the sheet is as well
            self.look = Some(theme.look());
            self.shades = shades(theme);
            self.nearest.clear();
            self.known.clear();
            self.turn = false;
        }
        let paper = theme.paper();
        let area = buf.area;
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                if photos.iter().any(|photo| photo.contains((x, y).into())) {
                    continue;
                }
                let cell = &mut buf[(x, y)];
                let (ink, ground) = (self.near(cell.fg), self.near(cell.bg));
                cell.set_fg(ink);
                cell.set_bg(if ground == paper { Color::Reset } else { ground });
                let ground = if ground == Color::Reset { paper } else { ground };
                let Some(at) = QUARTERS.iter().position(|quarter| *quarter == cell.symbol()).filter(|at| *at > 0) else { continue };
                if ink == ground {
                    cell.set_symbol(" ");
                } else if swapped(ink, ground) {
                    // the same picture can be said two ways, and one of them is enough
                    cell.set_symbol(QUARTERS[15 - at]).set_fg(ground).set_bg(if ink == paper { Color::Reset } else { ink });
                }
            }
        }
        self.count(buf);
        let full = self.known.len() > MOST;
        if full {
            self.known.clear();
            self.count(buf);
            self.turn = !self.turn;
        }
        full
    }

    fn near(&mut self, color: Color) -> Color {
        let Color::Rgb(r, g, b) = color else { return color };
        let shades = &self.shades;
        // one bit off each part is not seen, and is an eighth of the asking
        let key = (r & !1, g & !1, b & !1);
        let (r, g, b) = *self.nearest.entry(key).or_insert_with(|| nearest(shades, (r, g, b)));
        Color::Rgb(r, g, b)
    }

    fn count(&mut self, buf: &Buffer) {
        // a blank is only a ground, and grounds are not kept on the sheet
        for cell in buf.content.iter().filter(|c| c.symbol() != " ") {
            self.known.insert(self.hash.hash_one((cell.symbol(), cell.fg, cell.bg, cell.modifier)));
        }
    }

    /// What to say to the terminal for a new sheet.
    pub fn fresh(&self, paper: Color) -> String {
        let Color::Rgb(r, g, b) = paper else { return String::new() };
        let b = if self.turn { b ^ 1 } else { b };
        format!("\x1b]11;rgb:{r:02x}/{g:02x}/{b:02x}\x1b\\")
    }
}

fn swapped(ink: Color, ground: Color) -> bool {
    let number = |color| if let Color::Rgb(r, g, b) = color { u32::from_be_bytes([0, r, g, b]) } else { 0 };
    number(ink) < number(ground)
}

fn nearest(shades: &[Rgb], color: Rgb) -> Rgb {
    let far = |shade: &Rgb| {
        let part = |a: u8, b: u8, weight: i32| (i32::from(a) - i32::from(b)).pow(2) * weight;
        // the eye minds green the most
        part(shade.0, color.0, 3) + part(shade.1, color.1, 5) + part(shade.2, color.2, 2)
    };
    shades.iter().copied().min_by_key(far).unwrap_or(color)
}

/// The shades of a look: the ones its words and its glass are in, and then the ones that say
/// the most about its scene.
fn shades(theme: &Theme) -> Vec<Rgb> {
    let rgb = |color| if let Color::Rgb(r, g, b) = color { Some((r, g, b)) } else { None };
    let paper = theme.paper();
    let tints = crate::ui::tints(theme);
    let mut out: Vec<Rgb> = Vec::new();
    let tokens = [
        Token::Text, Token::TextStrong, Token::Muted, Token::Faint, Token::Accent, Token::AccentDim, Token::Border,
        Token::BorderFocus, Token::Info, Token::Ok, Token::Warn, Token::Danger, Token::Unread,
    ];
    let named = tokens.into_iter().map(|token| theme.color(token)).chain((0..8).map(|at| theme.hue(at)));
    for color in std::iter::once(paper).chain(named).chain(tints).chain(tints.map(|tint| paint::mix(paper, tint, 0.62))) {
        out.extend(rgb(color).filter(|color| !out.contains(color)));
    }
    let mut seen: HashMap<Rgb, u32> = HashMap::new();
    let area = Rect::new(0, 0, 96, 34);
    for now in [20.0, 57.3, 83.0, 140.0] {
        let mut buf = Buffer::empty(area);
        World::default().draw(&mut buf, theme, area, area, now, 1.0, None);
        for cell in &buf.content {
            let lit = bits(cell.symbol()).unwrap_or(0).count_ones();
            for (color, share) in [(cell.fg, lit), (cell.bg, 8 - lit)] {
                let color = if color == Color::Reset { paper } else { color };
                for (color, share) in [(color, share * 2), (paint::mix(color, tints[1], 0.62), share), (paint::mix(color, paper, 0.5), share)] {
                    if share > 0 && let Some((r, g, b)) = rgb(color) {
                        *seen.entry((r & !3, g & !3, b & !3)).or_default() += share;
                    }
                }
            }
        }
    }
    out.extend(cut(seen.into_iter().collect(), SHADES));
    out
}

/// So many colours for all of these: the box they are in is cut in two where it is widest,
/// and again, and each box that is left has one.
fn cut(colors: Vec<(Rgb, u32)>, many: usize) -> Vec<Rgb> {
    let part = |color: &Rgb, at: usize| [color.0, color.1, color.2][at];
    let widest = |of: &[(Rgb, u32)]| {
        (0..3)
            .map(|at| {
                let (low, high) = of.iter().fold((255, 0), |(low, high), (c, _)| (part(c, at).min(low), part(c, at).max(high)));
                (high - low.min(high), at)
            })
            .max()
            .unwrap_or_default()
    };
    let mut boxes = vec![colors];
    while boxes.len() < many {
        // a rare colour counts, but less than one that is everywhere
        let worth = |of: &Vec<(Rgb, u32)>| f64::from(widest(of).0) * f64::from(of.iter().map(|c| c.1).sum::<u32>()).powf(0.25);
        let Some(at) = (0..boxes.len()).max_by(|a, b| worth(&boxes[*a]).total_cmp(&worth(&boxes[*b]))) else { break };
        let (wide, along) = widest(&boxes[at]);
        if wide == 0 {
            break;
        }
        let mut one = boxes.swap_remove(at);
        one.sort_unstable_by_key(|(c, _)| (part(c, along), *c));
        let middle = (u16::from(part(&one[0].0, along)) + u16::from(part(&one[one.len() - 1].0, along))) / 2;
        let half = one.partition_point(|(c, _)| u16::from(part(c, along)) <= middle);
        let rest = one.split_off(half);
        boxes.extend([one, rest]);
    }
    let mean = |of: Vec<(Rgb, u32)>| {
        let all: u64 = of.iter().map(|c| u64::from(c.1)).sum();
        let part = |at: usize| (of.iter().map(|(c, n)| u64::from(part(c, at)) * u64::from(*n)).sum::<u64>() / all.max(1)) as u8;
        (part(0), part(1), part(2))
    };
    boxes.into_iter().filter(|of| !of.is_empty()).map(mean).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_drawn_in_so_many_shades_and_no_more() {
        for look in Look::ALL {
            let theme = Theme::of(look);
            let mut sheet = Sheet::default();
            let area = Rect::new(0, 0, 80, 30);
            let mut buf = Buffer::empty(area);
            World::default().draw(&mut buf, &theme, area, area, 33.0, 1.0, None);
            sheet.fit(&mut buf, &theme, &[]);
            let used: HashSet<Color> = buf.content.iter().flat_map(|c| [c.fg, c.bg]).collect();
            assert!(sheet.shades.len() <= SHADES + 26 && used.len() > 5, "{} {}", look.name(), sheet.shades.len());
            assert!(used.iter().all(|c| !matches!(c, Color::Rgb(r, g, b) if !sheet.shades.contains(&(*r, *g, *b)))));
        }
    }

    #[test]
    fn a_new_sheet_is_asked_for_before_the_old_one_is_full() {
        let theme = Theme::of(Look::Koi);
        let mut sheet = Sheet::default();
        let mut asked = 0;
        for frame in 0..40usize {
            let mut buf = Buffer::empty(Rect::new(0, 0, 100, 10));
            sheet.fit(&mut buf, &theme, &[]);
            for (at, cell) in buf.content.iter_mut().enumerate() {
                let n = frame * 1000 + at;
                let (r, g, b) = sheet.shades[n % sheet.shades.len()];
                cell.set_char(char::from_u32(0x4e00 + (n / 7 % 9000) as u32).unwrap()).set_fg(Color::Rgb(r, g, b));
            }
            let before = sheet.turn;
            if sheet.fit(&mut buf, &theme, &[]) {
                asked += 1;
                assert_ne!(before, sheet.turn);
            }
            assert!(sheet.known.len() <= MOST);
        }
        assert!(asked >= 5, "{asked}");
    }

    #[test]
    fn a_photo_keeps_its_own_colours() {
        let theme = Theme::of(Look::Koi);
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 1));
        let odd = Color::Rgb(250, 3, 201);
        buf.content.iter_mut().for_each(|cell| {
            cell.set_symbol("\u{2580}").set_fg(odd);
        });
        Sheet::default().fit(&mut buf, &theme, &[Rect::new(0, 0, 2, 1)]);
        assert_eq!(buf[(1, 0)].fg, odd);
        assert_ne!(buf[(2, 0)].fg, odd);
    }
}
