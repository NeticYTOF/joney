//! Linking a phone, and what is there before a chat is open: the name, and what to do next.
//!
//! The name is glazed tiles, a letter to each, the way janem's is. The dot of the j is the
//! only thing that moves. It drops into place when joney starts, and while there is
//! something to wait for it hops, which is the whole progress indicator.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Span;

use super::text::fit_keys;
use super::{Key, button, cell_width, centre, over, word, wrap};
use crate::app::{App, Hit, Linking};
use crate::paint;
use crate::pictures::Qr;
use crate::popup::Act;
use crate::theme::{Theme, Token};

/// the name in pixels, two to a cell, without the dot
const NAME: [&str; 14] = [
    "                                        ",
    "                                        ",
    "                                        ",
    "  ##   #####   ######    #####   ##   ##",
    "  ##  #######  #######  #######  ##   ##",
    "  ##  ##   ##  ##   ##  ##   ##  ##   ##",
    "  ##  ##   ##  ##   ##  #######  ##   ##",
    "  ##  ##   ##  ##   ##  #######  ##   ##",
    "  ##  ##   ##  ##   ##  ##       ##   ##",
    "  ##  #######  ##   ##  #######  #######",
    "  ##   #####   ##   ##   ######   ######",
    "  ##                                  ##",
    "####                              ######",
    "###                               ##### ",
];
/// which columns of the name each letter is, one tile to a letter
const LETTERS: [(usize, usize); 5] = [(0, 4), (6, 13), (15, 22), (24, 31), (33, 40)];
/// glaze either side of a letter
const RIM: usize = 2;
/// every letter with its rim, and a cell of wall between one tile and the next
const NAME_WIDTH: u16 = 56;
/// pixels of glaze above the name for the dot to move in
const SKY: usize = 4;
/// how tall a tile is in pixels: the sky, the name, and a rim under it
const TILE: usize = SKY + NAME.len() + RIM;

/// what a code is drawn on and in. a camera has to tell one from the other whatever the
/// terminal and the theme are, so these two are not the theme's to choose
const PAPER: Color = Color::Rgb(0xff, 0xff, 0xff);
const INK: Color = paint::BLACK;
/// how many squares of margin a code has round it, the most that fits. four is what the
/// standard asks for, and two is as few as a phone can be counted on to put up with
const MARGINS: [usize; 3] = [4, 3, 2];
/// the squares along a side of the code whatsapp gives, to keep its place while it comes
const SQUARES: usize = 57;
/// the least room the words beside a code can say anything in
const BESIDE: u16 = 24;

/// one row of the words
enum Line {
    Words(Vec<Span<'static>>),
    Button(&'static str, Act),
}

/// some rows that belong together, and how soon they go when there is no room: nought never
struct Block(u8, Vec<Line>);

fn head(theme: &Theme, text: &str, width: usize, token: Token) -> Block {
    let lines = wrap(text, width).into_iter().take(4);
    Block(0, lines.map(|line| Line::Words(vec![Span::styled(line, theme.bold(token))])).collect())
}

/// what a step means, in a sentence or two that a short terminal can do without
fn about(theme: &Theme, text: &str, width: usize) -> Block {
    Block(2, wrap(text, width).into_iter().map(|line| Line::Words(vec![Span::styled(line, theme.style(Token::Muted))])).collect())
}

/// something to do on the phone, with its number in front
fn todo(theme: &Theme, number: usize, text: &str, width: usize) -> Block {
    let lines = wrap(text, width.saturating_sub(3)).into_iter().enumerate();
    Block(0, lines.map(|(at, line)| {
        let count = if at == 0 { format!("{number}  ") } else { "   ".to_owned() };
        Line::Words(vec![Span::styled(count, theme.bold(Token::Accent)), Span::styled(line, theme.style(Token::Text))])
    }).collect())
}

fn air() -> Block {
    Block(1, vec![Line::Words(Vec::new())])
}

/// what there is to say about linking right now
fn step(theme: &Theme, link: &Linking, width: usize, fits: bool) -> Vec<Block> {
    let mut out = vec![head(theme, "Link joney to your phone", width, Token::TextStrong), air()];
    if let Some(problem) = &link.problem {
        out.push(head(theme, problem, width, Token::Danger));
        out.extend([air(), Block(0, vec![Line::Button(" Try again ", Act::Link)])]);
        out.push(Block(0, vec![Line::Button(" Use my phone number instead ", Act::LinkByPhone)]));
        return out;
    }
    let last = if link.code.is_some() { "Tap Link a device, then Link with phone number instead" } else { "Tap Link a device, and point the phone at the code" };
    out.push(todo(theme, 1, "Open WhatsApp on your phone", width));
    out.push(todo(theme, 2, "Go to Settings, then Linked devices", width));
    out.push(todo(theme, 3, last, width));
    if let Some((code, phone)) = &link.code {
        out.push(todo(theme, 4, &format!("Type this code, for +{phone}"), width));
        out.push(air());
        let tile = theme.bold(Token::Accent).bg(theme.color(Token::Accent)).fg(theme.paper());
        out.push(Block(0, vec![Line::Words(vec![Span::raw("   "), Span::styled(format!("  {code}  "), tile)])]));
        return out;
    }
    out.push(air());
    if link.qr.is_none() {
        if !link.expired {
            out.push(about(theme, "Getting a code from WhatsApp\u{2026}", width));
        } else {
            out.push(about(theme, "That code expired, getting another.", width));
            // A host that never answers is not a slow host: after a few seconds of nothing the
            // screen says so instead of spinning, and the phone-number button is already there.
            if link.asked.is_some_and(|at| at.elapsed().as_secs() >= 15) {
                out.push(about(theme, "joney's helper has not sent another code yet. Use your phone number instead, or open joney again.", width));
            }
        }
    } else if !fits {
        out.push(head(theme, "This window is too small for the code. Make it bigger, or its letters smaller, or use your phone number", width, Token::Warn));
        // A code too small to scan is worse than no code. When the host sent the string rather
        // than a picture, the string is the code itself, so it is shown instead of a smudge.
        if let Some(text) = link.qr.as_ref().and_then(Qr::text) {
            out.push(air());
            out.push(about(theme, "The code itself:", width));
            let lines = wrap(text, width).into_iter().map(|line| {
                Line::Words(vec![Span::styled(line, theme.style(Token::Text))])
            });
            out.push(Block(0, lines.collect()));
        }
    } else if let Some(until) = link.until {
        let left = until.saturating_duration_since(Instant::now()).as_secs();
        out.push(about(theme, &format!("Another code takes its place in {left} seconds"), width));
    }
    out.push(Block(0, vec![Line::Button(" Use my phone number instead ", Act::LinkByPhone)]));
    out
}

/// how many rows some blocks take
fn tall(blocks: &[Block]) -> usize {
    blocks.iter().map(|block| block.1.len()).sum()
}

/// let go of what matters least until the rest fits, the last of it first
fn squeeze(blocks: &mut Vec<Block>, room: usize) {
    for weight in [2, 1] {
        while tall(blocks) > room
            && let Some(at) = blocks.iter().rposition(|block| block.0 == weight)
        {
            blocks.remove(at);
        }
    }
}

/// linking a phone: a code to scan with what to do about it beside it, or a code to type
pub(super) fn draw(buf: &mut Buffer, app: &App, area: Rect) {
    let Some(link) = &app.linking else { return };
    let theme = &app.theme;
    let busy = link.qr.is_none() && link.code.is_none() && link.problem.is_none();
    // whatever there is no code to scan for is only words
    let squares = link.qr.as_ref().map_or(SQUARES, |code| code.side);
    let scans = link.problem.is_none() && link.code.is_none();
    let place = if scans { place(squares, area) } else { None };
    let (wide, high) = place.map_or((0, 0), |place| place.size);
    let gap = if place.is_some() { 3 } else { 0 };
    let words = area.width.saturating_sub(wide + gap + 4).min(44);
    let across = wide + gap + words;
    let mut said = step(theme, link, words.into(), place.is_some());
    let high = high.max(tall(&said) as u16 + 3).min(area.height);
    // a screen with a lot to spare keeps the name over it
    let name_rows = (TILE / 2) as u16 + 1;
    let named = area.width >= NAME_WIDTH + 6 && area.height >= high + name_rows + 2;
    let above = if named { name_rows } else { 0 };
    let left = area.x + (area.width - if named { across.max(NAME_WIDTH) } else { across }) / 2;
    let top = area.y + (area.height - high - above) / 2;
    if named {
        name(buf, app, left, top, busy);
    }
    let mut at = Rect { x: left, y: top + above, width: words, height: high };
    if let Some(place) = place {
        let card = Rect { x: left, y: top + above, width: place.size.0, height: place.size.1 };
        match &link.qr {
            Some(code) => squares_of(buf, code, place.margin, card),
            // its place is kept, so the words do not jump when it comes
            None => paint::outline(buf, theme, card, theme.color(Token::BorderFocus)),
        }
        at = Rect { x: card.right() + gap, y: card.y + 1, height: high - 1, ..at };
    }
    squeeze(&mut said, at.height.saturating_sub(2).into());
    lines(buf, app, &said, at);
    let keys = fit_keys("Enter use my number  Esc not now", "  ", at.width.into());
    paint::write(buf, at.x, at.bottom() - 1, area.right(), &paint::keys(theme, &keys));
}

/// write some blocks down from a corner, a row to a line
fn lines(buf: &mut Buffer, app: &App, blocks: &[Block], area: Rect) {
    for (at, line) in blocks.iter().flat_map(|block| &block.1).enumerate() {
        let y = area.y + at as u16;
        if y >= area.bottom() {
            break;
        }
        match line {
            Line::Words(spans) => {
                paint::write(buf, area.x, y, area.right(), spans);
            }
            Line::Button(words, act) => {
                button(buf, app, (area.x.saturating_sub(1), y), words, Key::Plain, Hit::Do(act.clone()));
            }
        }
        // the words come up one after another on the first frame
        let shown = app.motion.enter(&format!("login:{at}"), 260.0 + 90.0 * at as f32);
        let row = Rect { y, height: 1, width: area.width, ..area };
        paint::veil(buf, row, app.theme.color(Token::Surface), 1.0 - shown);
    }
}

/// where a code goes: its margin, and how many cells it takes across and down
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    margin: usize,
    size: (u16, u16),
}

/// the place for a code of so many squares, or nothing when the terminal has none for it
fn place(squares: usize, area: Rect) -> Option<Place> {
    MARGINS.into_iter().find_map(|margin| {
        let side = squares + margin * 2;
        let size = (side as u16, side.div_ceil(2) as u16);
        (size.0 + 3 + BESIDE <= area.width && size.1 <= area.height).then_some(Place { margin, size })
    })
}

/// a code, two squares to a cell, dark on light with its margin round it
fn squares_of(buf: &mut Buffer, code: &Qr, margin: usize, card: Rect) {
    let tone = |x: usize, y: usize| {
        let dark = x >= margin && y >= margin && code.dark(x - margin, y - margin);
        if dark { INK } else { PAPER }
    };
    for row in 0..card.height {
        for column in 0..card.width {
            let (x, y) = (column as usize, row as usize * 2);
            let cell = &mut buf[(card.x + column, card.y + row)];
            cell.reset();
            cell.set_symbol("\u{2580}").set_style(Style::default().fg(tone(x, y)).bg(tone(x, y + 1)));
        }
    }
}

fn name(buf: &mut Buffer, app: &App, left: u16, top: u16, busy: bool) {
    let theme = &app.theme;
    // the letters are the paper showing through a tile of one of the look's colours
    let ink = theme.paper();
    // how high the dot is off its seat, in pixels
    let lift = if busy {
        match app.motion.cycle(760.0) {
            // thrown up and pulled back: a parabola, not a slide
            Some(at) => (4.0 * at * (1.0 - at) * SKY as f32).round() as usize,
            None => 0,
        }
    } else {
        ((1.0 - app.motion.enter("login:dot", 420.0)) * SKY as f32).round() as usize
    };
    let seat = SKY - lift.min(SKY);
    let mut x = left;
    for (index, (from, to)) in LETTERS.iter().enumerate() {
        let glaze = theme.hue(index as u64);
        let pixel = |column: usize, y: usize| -> Color {
            let Some(column) = column.checked_sub(RIM).filter(|at| from + at < *to) else {
                return glaze;
            };
            if index == 0 && column >= 2 && (y == seat || y == seat + 1) {
                return ink;
            }
            let row = y.checked_sub(SKY).and_then(|y| NAME.get(y));
            match row {
                Some(row) if row.as_bytes().get(from + column) == Some(&b'#') => ink,
                _ => glaze,
            }
        };
        for column in 0..to - from + RIM * 2 {
            for row in 0..TILE / 2 {
                let at = (x + column as u16, top + row as u16);
                if at.0 < buf.area.right() && at.1 < buf.area.bottom() {
                    buf[at].set_symbol("\u{2580}").set_fg(pixel(column, row * 2)).set_bg(pixel(column, row * 2 + 1));
                }
            }
        }
        x += (to - from + RIM * 2) as u16 + 1;
    }
}

/// where the conversation will be, before there is one: the name, and what can be done
pub(super) fn welcome(buf: &mut Buffer, app: &App, area: Rect) {
    let theme = &app.theme;
    let big = area.width >= NAME_WIDTH + 4 && area.height >= 20;
    let name_rows = if big { (TILE / 2) as u16 + 1 } else { 1 };
    let ways = [
        ("Open a chat", "Enter", Hit::Search),
        ("Start a new one", "Ctrl+N", Hit::Do(Act::NewChat)),
        ("Change the theme", "F3", Hit::Do(Act::Themes)),
        ("See what the keys do", "F1", Hit::Do(Act::Help)),
    ];
    let tall = name_rows + 3 + ways.len() as u16;
    let top = area.y + area.height.saturating_sub(tall) / 2;
    if big {
        name(buf, app, area.x + (area.width - NAME_WIDTH) / 2, top, !app.loaded);
    } else {
        centre(buf, area, top, &[Span::styled("joney", theme.bold(Token::TextStrong))]);
    }
    let pitch = if app.loaded { "WhatsApp, in your terminal" } else { "Getting your chats\u{2026}" };
    centre(buf, area, top + name_rows, &[Span::styled(pitch, theme.style(Token::Muted))]);
    let wide = 30.min(area.width.saturating_sub(2));
    let x = area.x + (area.width - wide) / 2;
    for (at, (words, key, what)) in ways.into_iter().enumerate() {
        let y = top + name_rows + 2 + at as u16;
        if y >= area.bottom() {
            break;
        }
        let line = Rect::new(x, y, wide, 1);
        let key_at = line.right() - cell_width(key) as u16;
        word(buf, app, (x, y), key_at, words, what.clone());
        let token = if over(app, line) { Token::Accent } else { Token::Faint };
        paint::write(buf, key_at, y, line.right(), &[Span::styled(key, theme.style(token))]);
        super::hit(app, line, what);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_is_as_wide_as_it_says_and_every_letter_is_there() {
        let wide: usize = LETTERS.iter().map(|(from, to)| to - from + RIM * 2 + 1).sum();
        assert_eq!(wide - 1, usize::from(NAME_WIDTH));
        assert!(NAME.iter().all(|row| row.len() == LETTERS[4].1));
    }

    #[test]
    fn a_code_has_as_much_margin_as_fits_and_never_less_than_two() {
        assert_eq!(place(57, Rect::new(0, 0, 200, 60)).unwrap().margin, 4);
        assert_eq!(place(57, Rect::new(0, 0, 200, 31)).unwrap().margin, 2);
        assert_eq!(place(57, Rect::new(0, 0, 200, 30)), None);
        assert_eq!(place(57, Rect::new(0, 0, 80, 60)), None);
    }
}
