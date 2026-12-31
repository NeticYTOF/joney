//! The glass a message is written on.
//!
//! The scenery is painted after the words, the way janem paints it. So while the words are
//! drawn it is only noted where there is glass, and once the scene is there the glass is laid
//! over it: whatever is behind keeps its shape and loses some of its colour, and a word that
//! could not be read on what that comes to is moved until it can.

use ratatui::buffer::Buffer;
use ratatui::style::Color;

use crate::paint;
use crate::scenery::bits;
use crate::theme::{Theme, Token};

/// how much of its own colour a bubble has. the rest is what is behind it
pub(super) const THICK: f32 = 0.62;

/// one row of glass
#[derive(Debug, Clone, Copy)]
pub struct Pane {
    pub x: u16,
    pub y: u16,
    /// how wide it is without the half cell at each end
    pub wide: u16,
    pub tint: Color,
    pub thick: f32,
    pub shape: Shape,
}

/// what part of its cells a row of glass covers
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// all of them, and half a cell more at each end
    Row,
    /// the last half row of a bubble, under the words
    Foot,
    /// all of them and nothing more, for a bar from side to side
    Flat,
    /// the lower half of them, for the half row over something
    Over,
    /// the upper half of them, for the half row under something
    Under,
}

/// which cells have a ground of their own before anything is painted behind them
pub(super) fn solid(buf: &Buffer) -> Vec<bool> {
    buf.content.iter().map(|cell| cell.bg != Color::Reset).collect()
}

/// lay the glass
pub(super) fn lay(buf: &mut Buffer, theme: &Theme, panes: &[Pane], solid: &[bool]) {
    let paper = theme.paper();
    let strong = theme.color(Token::TextStrong);
    let known = |color: Color| if matches!(color, Color::Rgb(..)) { color } else { paper };
    for pane in panes {
        let ends = u16::from(matches!(pane.shape, Shape::Row | Shape::Foot));
        let (from, end) = (pane.x.saturating_sub(ends), (pane.x + pane.wide + ends).saturating_sub(1));
        for x in from..=end {
            if !buf.area.contains((x, pane.y).into()) || solid[buf.index_of(x, pane.y)] {
                continue;
            }
            let cell = &mut buf[(x, pane.y)];
            let over = |color: Color| paint::mix(color, pane.tint, pane.thick);
            let ground = known(cell.bg);
            let shape = match (pane.shape, x == from, x == end) {
                (Shape::Over, ..) => "\u{2584}",
                (Shape::Under, ..) => "\u{2580}",
                (Shape::Foot, true, _) => "\u{259d}",
                (Shape::Foot, _, true) => "\u{2598}",
                (Shape::Foot, ..) => "\u{2580}",
                (Shape::Row, true, _) => "\u{2590}",
                (Shape::Row, _, true) => "\u{258c}",
                _ => {
                    match bits(cell.symbol()) {
                        Some(0) | None => {}
                        Some(_) => {
                            cell.set_fg(over(known(cell.fg))).set_bg(over(ground));
                            continue;
                        }
                    }
                    let ground = over(ground);
                    cell.set_bg(ground);
                    if cell.symbol() != " " && matches!(cell.fg, Color::Rgb(..)) {
                        cell.set_fg(paint::legible(cell.fg, ground, strong));
                    }
                    continue;
                }
            };
            // an edge fills half a cell, so what is behind each half comes to one colour
            let here = bits(cell.symbol()).unwrap_or(0);
            let mask = bits(shape).unwrap_or(0xff);
            let ink = known(cell.fg);
            let behind = |mask: u8| paint::mix(ground, ink, (here & mask).count_ones() as f32 / mask.count_ones().max(1) as f32);
            let (lit, rest) = (over(behind(mask)), behind(!mask));
            cell.set_symbol(shape).set_fg(lit);
            cell.set_bg(if rest == paper { Color::Reset } else { rest });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::looks::Look;
    use ratatui::layout::Rect;

    fn pane(tint: Color) -> Pane {
        Pane { x: 1, y: 0, wide: 18, tint, thick: THICK, shape: Shape::Row }
    }

    #[test]
    fn what_is_behind_a_bubble_shows_through_it() {
        for look in Look::ALL {
            let theme = Theme::of(look);
            let [mine, theirs] = super::super::talk::tints(&theme);
            for tint in [mine, theirs] {
                let mut buf = Buffer::empty(Rect::new(0, 0, 20, 1));
                buf[(5, 0)].set_symbol("\u{2580}").set_fg(theme.pigment(0.0)).set_bg(theme.pigment(0.5));
                let own = solid(&Buffer::empty(buf.area));
                lay(&mut buf, &theme, &[pane(tint)], &own);
                assert_eq!(buf[(5, 0)].symbol(), "\u{2580}");
                assert_ne!(buf[(5, 0)].bg, buf[(9, 0)].bg, "{}", look.name());
            }
        }
    }

    /// what is behind a word was already dimmed for it by the scenery, but not for the glass
    #[test]
    fn words_on_glass_can_be_read_in_every_look() {
        for look in Look::ALL {
            let theme = Theme::of(look);
            for tint in super::super::talk::tints(&theme) {
                for token in [Token::Text, Token::Muted, Token::Faint, Token::Accent, Token::Info, Token::Danger] {
                    for behind in [0.0, 0.2, 0.4, 0.6, 0.8] {
                        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 1));
                        let ground = paint::mix(theme.paper(), theme.pigment(behind), 0.4);
                        buf[(5, 0)].set_symbol("a").set_fg(theme.color(token)).set_bg(ground);
                        let own = solid(&Buffer::empty(buf.area));
                        lay(&mut buf, &theme, &[pane(tint)], &own);
                        let got = paint::contrast(buf[(5, 0)].fg, buf[(5, 0)].bg);
                        assert!(got >= 4.4, "{} {token:?}: {got:.2}", look.name());
                    }
                }
            }
        }
    }
}
