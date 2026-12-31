//! Paint: colour arithmetic, slabs of colour, and lists.
//!
//! What lies behind the words is the terminal's own background, and only a panel is
//! filled: the row the keys are on, a nameplate, the box that is typed in, a popup. A
//! field is a slab whose top and bottom edges are half a cell tall. Everything that knows
//! how to do that to a buffer is here. This is janem's.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::app::App;
use crate::looks::Stroke;
use crate::theme::{Theme, Token};
use crate::ui::cell_width;

/// the two terminals every word that is not on a panel has to be read on
pub const BLACK: Color = Color::Rgb(0, 0, 0);
pub const GREY: Color = Color::Rgb(0x80, 0x80, 0x80);

/// what words fade out towards when there is no telling what is behind them
const AWAY: Color = Color::Rgb(0x4a, 0x50, 0x60);

fn rgb(color: Color) -> Option<(u8, u8, u8)> {
    match color {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        _ => None,
    }
}

/// a colour part way between two others. a colour the terminal names itself has no
/// numbers to mix, so it changes over at the half way point
pub fn mix(from: Color, to: Color, share: f32) -> Color {
    let share = share.clamp(0.0, 1.0);
    match (rgb(from), rgb(to)) {
        (Some(a), Some(b)) => {
            let one = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * share).round() as u8;
            Color::Rgb(one(a.0, b.0), one(a.1, b.1), one(a.2, b.2))
        }
        _ if share < 0.5 => from,
        _ => to,
    }
}

fn luminance((r, g, b): (u8, u8, u8)) -> f32 {
    let one = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * one(r) + 0.7152 * one(g) + 0.0722 * one(b)
}

/// how far apart two colours are for reading, one to twenty one
pub fn contrast(a: Color, b: Color) -> f32 {
    let (Some(a), Some(b)) = (rgb(a), rgb(b)) else {
        return 21.0;
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// a colour somebody else chose, moved toward the text colour until it can be read
///
/// a role colour is picked on discord's own background by a person who has never seen
/// this one, and navy on pine is a name nobody can read
pub fn legible(color: Color, on: Color, text: Color) -> Color {
    until(color, on, text, 2.5, 8)
}

/// the same for a quiet word: a heading, or the name of somebody who is out. there is less
/// to it than to a name in the conversation, so it is held to what the quiet tokens are, and
/// goes there in small steps so it is moved no further and keeps what it can of its hue
pub fn quiet(color: Color, on: Color, text: Color) -> Color {
    until(color, on, text, 3.0, 40)
}

fn until(color: Color, on: Color, text: Color, grey: f32, steps: u8) -> Color {
    // the terminal's own background could be anything, so black and grey stand in for it
    let reads = |color: Color| match rgb(on) {
        Some(_) => contrast(color, on) >= 4.5,
        None => contrast(color, BLACK) >= 4.5 && contrast(color, GREY) >= grey,
    };
    let mut out = color;
    for step in 1..=steps {
        if reads(out) {
            break;
        }
        out = mix(color, text, f32::from(step) / f32::from(steps));
    }
    out
}

/// fill a rectangle with a tone, taking whatever was drawn there with it
pub fn fill(buf: &mut Buffer, area: Rect, color: Color) {
    let area = area.intersection(buf.area);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buf[(x, y)];
            cell.reset();
            cell.set_bg(color);
        }
    }
}

/// change the tone under a rectangle and leave what is written on it
pub fn tint(buf: &mut Buffer, area: Rect, color: Color) {
    let area = area.intersection(buf.area);
    buf.set_style(area, Style::default().bg(color));
}

/// the glyphs one hand draws with: along, down, and the four corners
fn hand(stroke: Stroke, at: u16) -> (&'static str, &'static str, [&'static str; 4]) {
    const ROUND: [&str; 4] = ["\u{256d}", "\u{256e}", "\u{2570}", "\u{256f}"];
    match stroke {
        Stroke::Plain => ("\u{2500}", "\u{2502}", ROUND),
        Stroke::Stitch => ("\u{254d}", "\u{254f}", ROUND),
        Stroke::Inlay => ("\u{2501}", "\u{2503}", ["\u{25c6}"; 4]),
        Stroke::Double => ("\u{2550}", "\u{2551}", ["\u{2554}", "\u{2557}", "\u{255a}", "\u{255d}"]),
        // the brush presses for a few cells and lifts for a couple
        Stroke::Brush => (if at % 9 < 6 { "\u{2501}" } else { "\u{2500}" }, "\u{2502}", ROUND),
        Stroke::Dash => ("\u{2504}", "\u{2506}", ROUND),
        Stroke::Dots => ("\u{2508}", "\u{250a}", ["\u{2218}"; 4]),
        Stroke::Seam => (
            ["\u{2500}", "\u{2500}", "\u{2501}", "\u{2500}", "\u{254c}"][usize::from(at * 7 % 11 % 5)],
            "\u{2503}",
            ["\u{2727}"; 4],
        ),
    }
}

/// the upright between two panes. it is the same quiet line in every look: the hand is for
/// cards, and a divider is only there to say where one thing stops
pub fn upright() -> &'static str {
    "\u{2502}"
}

/// a line round a rectangle in the look's hand, its colour washing gently along it
pub fn outline(buf: &mut Buffer, theme: &Theme, area: Rect, color: Color) {
    let area = area.intersection(buf.area);
    if area.width < 2 || area.height < 2 {
        return;
    }
    let stroke = theme.look().recipe().stroke;
    let wash = |x: u16, y: u16| mix(color, theme.pigment(f32::from(x + y) / 70.0), 0.2);
    let (right, bottom) = (area.right() - 1, area.bottom() - 1);
    let mut put = |x: u16, y: u16, glyph: &str| {
        buf[(x, y)].set_symbol(glyph).set_fg(wash(x, y));
    };
    for x in area.x + 1..right {
        put(x, area.y, hand(stroke, x).0);
        put(x, bottom, hand(stroke, x + 4).0);
    }
    for y in area.y + 1..bottom {
        put(area.x, y, hand(stroke, y).1);
        put(right, y, hand(stroke, y).1);
    }
    let corners = hand(stroke, 0).2;
    put(area.x, area.y, corners[0]);
    put(right, area.y, corners[1]);
    put(area.x, bottom, corners[2]);
    put(right, bottom, corners[3]);
}

/// a line across a card at `y`, joined to its sides, and what is under it edged in the same
/// colour: a part of the card that is for something else than the rest of it
pub fn shelf(buf: &mut Buffer, theme: &Theme, card: Rect, y: u16, color: Color) {
    let stroke = theme.look().recipe().stroke;
    let (left, right) = match stroke {
        Stroke::Double => ("\u{2560}", "\u{2563}"),
        Stroke::Inlay | Stroke::Seam => ("\u{2523}", "\u{252b}"),
        _ => ("\u{251c}", "\u{2524}"),
    };
    outline(buf, theme, Rect { y, height: card.bottom() - y, ..card }, color);
    buf[(card.x, y)].set_symbol(left);
    buf[(card.right() - 1, y)].set_symbol(right);
}

/// a card: what was there is cleared away, and a line drawn round it
///
/// its cells are marked as its own, so the scenery stays outside it and is not behind its words
pub fn frame(buf: &mut Buffer, theme: &Theme, area: Rect, color: Color) {
    let area = area.intersection(buf.area);
    fill(buf, area, theme.color(Token::Overlay));
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buf[(x, y)];
            cell.set_fg(Color::Indexed(0));
            cell.underline_color = Color::Indexed(0);
        }
    }
    outline(buf, theme, area, color);
}

/// draw everything in a rectangle nearer to one colour, as if seen through a veil of it
///
/// the terminal's own background has no numbers to mix with. a veil of it takes the words
/// toward a slate instead, and a cell that shows it is never given a fill
pub fn veil(buf: &mut Buffer, area: Rect, color: Color, share: f32) {
    if share <= 0.0 {
        return;
    }
    let area = area.intersection(buf.area);
    let color = if rgb(color).is_some() { color } else { AWAY };
    let through = |from: Color| if rgb(from).is_some() { mix(from, color, share) } else { from };
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buf[(x, y)];
            cell.fg = through(cell.fg);
            cell.bg = through(cell.bg);
        }
    }
}

/// write spans from a point, stopping at `end`. returns the column after the last one
pub fn write(buf: &mut Buffer, x: u16, y: u16, end: u16, spans: &[Span]) -> u16 {
    let mut x = x;
    if y < buf.area.top() || y >= buf.area.bottom() {
        return x;
    }
    let end = end.min(buf.area.right());
    for span in spans {
        if x >= end {
            break;
        }
        x = buf.set_span(x, y, span, end - x).0;
    }
    x
}

/// how many cells a run of spans takes
pub fn width_of(spans: &[Span]) -> usize {
    spans.iter().map(|span| cell_width(&span.content)).sum()
}

/// one row of a list
#[derive(Default)]
pub struct Row<'a> {
    /// what the row is, from the left
    pub left: Vec<Span<'a>>,
    /// what is true of it, against the right edge
    pub right: Vec<Span<'a>>,
    /// what this row is called between frames, so the light it leaves behind can fade
    pub key: String,
    /// open, though the cursor is somewhere else
    pub quiet: bool,
    /// what fills the row when the keys are on it, for a row that is not like the others
    pub fill: Option<Color>,
    /// how much of it is still to come, for a row of a list that has just opened
    pub veiled: f32,
    /// a line of air, a heading or anything else the cursor never lands on
    pub inert: bool,
    /// a heading the cursor can land on. it lights up without being filled, so it is never
    /// taken for the thing that is selected
    pub heading: bool,
}

/// where a list is scrolled to
///
/// it stays where it `was` until the cursor comes within two rows of its edge, and then
/// moves by as much as it takes to keep those two in sight. so a key press moves the
/// cursor or the list and never both, and there is always something to see past the
/// cursor. a list seen for the first time has the cursor in the middle of it
pub fn window(was: Option<usize>, selected: usize, total: usize, rows: usize) -> usize {
    if total <= rows {
        return 0;
    }
    let most = total - rows;
    let Some(was) = was else {
        return selected.saturating_sub(rows / 2).min(most);
    };
    let margin = 2.min(rows.saturating_sub(1) / 2);
    let lowest = (selected + margin + 1).saturating_sub(rows);
    let highest = selected.saturating_sub(margin);
    was.clamp(lowest.min(highest), highest).min(most)
}

/// the tone of a row that is open or picked while the keys are somewhere else: a step
/// lighter than whatever plane it lies on, or a tone of its own on the bare terminal
pub fn raised(theme: &Theme, plane: Color) -> Color {
    if rgb(plane).is_none() {
        return theme.color(Token::SurfaceAlt);
    }
    mix(plane, theme.color(Token::TextStrong), 0.15)
}

/// light a row: a wash of a colour behind it, and words that read on the wash
///
/// a colour that means something - somebody's role, a count, a swatch - is kept wherever it
/// can still be read, and a nameplate has a ground of its own and keeps that
pub(crate) fn light(buf: &mut Buffer, theme: &Theme, area: Rect, ground: Color, color: Color) {
    let area = area.intersection(buf.area);
    let strong = theme.color(Token::TextStrong);
    let wash = theme.wash(color, strong, 0.3);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buf[(x, y)];
            if cell.bg != ground {
                continue;
            }
            cell.set_bg(wash);
            if cell.symbol() != "\u{2588}" && contrast(cell.fg, wash) < 4.5 {
                cell.set_fg(strong);
            }
        }
    }
    buf.set_style(area, Style::default().add_modifier(Modifier::BOLD));
    buf[(area.x, area.y)].set_symbol(theme.icons.selection.trim_end()).set_fg(color);
}

/// draw a list, and say how far it was scrolled
///
/// the row the keys are on is washed with the accent and has a bar of it at its edge, and it
/// is the only row on screen that has both, so there is never a question of where a key will land.
/// it fills on the frame the key arrives; the row it left cools down behind it
#[allow(clippy::too_many_arguments)]
pub fn list(
    buf: &mut Buffer,
    app: &App,
    name: &str,
    area: Rect,
    rows: &[Row],
    selected: Option<usize>,
    focused: bool,
    plane: Color,
) -> usize {
    long_list(buf, app, name, area, (rows, 0, rows.len()), selected, focused, plane)
}

/// where a list is about to be scrolled to, for making only the rows that will show
pub fn offset(app: &App, name: &str, selected: Option<usize>, total: usize, area: Rect) -> usize {
    let rows = area.height as usize;
    let mut wheel = app.wheel.borrow_mut();
    if let Some((list, at, on)) = wheel.as_mut()
        && *list == name
    {
        if on.is_none_or(|on| on == selected) {
            *on = Some(selected);
            *at = (*at).min(total.saturating_sub(rows));
            return *at;
        }
        // the cursor has moved, so the list is where the cursor is again
        *wheel = None;
    }
    let was = app.list_offsets.borrow().get(name).copied();
    window(was, selected.unwrap_or(0), total, area.height as usize)
}

/// draw a list of which only some rows were made: the rows, which one of the whole list the
/// first of them is, and how many there are in all
#[allow(clippy::too_many_arguments)]
pub fn long_list(
    buf: &mut Buffer,
    app: &App,
    name: &str,
    area: Rect,
    (rows, first, total): (&[Row], usize, usize),
    selected: Option<usize>,
    focused: bool,
    plane: Color,
) -> usize {
    let theme = &app.theme;
    let height = area.height as usize;
    if height == 0 || area.width < 3 {
        return 0;
    }
    let offset = offset(app, name, selected, total, area);
    let was = app.list_offsets.borrow_mut().insert(name.to_owned(), offset);
    if was.is_some_and(|was| was != offset) {
        app.motion.fire(&format!("thumb:{name}"), 900.0);
    }
    let lit = raised(theme, plane);
    // a row that is somewhere else in its list than it was slides there, and what hangs under it
    // goes along. scrolling is not that, and a popup is typed in too fast for it
    let slides = app.motion.on() && !name.starts_with("popup:") && name != "suggestions";
    let mut gap = 0i32;
    let gaps: Vec<i32> = rows
        .iter()
        .enumerate()
        .skip(offset - first)
        .take(height)
        .map(|(index, row)| {
            let index = index + first;
            if slides && !row.inert {
                let at = app.motion.to(&format!("at:{name}:{}", row.key), index as f32, 190.0);
                gap = ((at - index as f32).round() as i32).clamp(-8, 8);
            }
            // where the keys are is never on its way
            if selected == Some(index) { 0 } else { gap }
        })
        .collect();
    // the ones that stay where they are first, so that what is moving goes over them, and the
    // row the keys are on over everything
    let mut order: Vec<usize> = (0..gaps.len()).collect();
    if gaps.iter().any(|gap| *gap != 0) {
        order.sort_by_key(|at| (selected == Some(at + offset), gaps[*at] != 0));
    }
    for (row, index) in order.into_iter().map(|at| (&rows[at + offset - first], at + offset)) {
        let y = i32::from(area.y) + (index - offset) as i32 + gaps[index - offset];
        if y < i32::from(area.y) || y >= i32::from(area.bottom()) {
            continue;
        }
        let line = Rect { y: y as u16, height: 1, ..area };
        let here = selected == Some(index);
        if gaps[index - offset] != 0 && !(row.left.is_empty() && row.right.is_empty()) {
            fill(buf, line, plane);
        }
        let full = if here || row.quiet { 1.0 } else { 0.0 };
        let glow = if row.inert {
            0.0
        } else {
            // up at once, down slowly
            let cooling = app.motion.to(
                &format!("{name}:{}", row.key),
                full,
                if full > 0.0 { 0.0 } else { 220.0 },
            );
            cooling.max(full)
        };
        // the row the keys were on keeps some of their colour for a moment, so where they came
        // from is seen as well as where they are
        let keyed = here && focused && !row.heading;
        let trail = if row.inert {
            0.0
        } else {
            let left = app.motion.to(
                &format!("keyed:{name}:{}", row.key),
                f32::from(keyed),
                if keyed { 0.0 } else { 300.0 },
            );
            if keyed { 0.0 } else { left }
        };
        let ground = mix(plane, lit, glow);
        // a row with nothing behind it shows the paper, so that is what the colour goes back to
        let trail = if trail < 0.04 { 0.0 } else { trail };
        let ground = if trail > 0.0 {
            mix(if rgb(ground).is_some() { ground } else { theme.paper() }, theme.wash(theme.color(Token::Accent), theme.color(Token::TextStrong), 0.3), trail * 0.7)
        } else {
            ground
        };
        if glow > 0.0 || trail > 0.0 {
            tint(buf, line, ground);
        }
        let right = width_of(&row.right) as u16;
        let edge = area.right().saturating_sub(1);
        let limit = if right > 0 { edge.saturating_sub(right + 1) } else { edge };
        write(buf, area.x + 2, line.y, limit, &row.left);
        write(buf, edge.saturating_sub(right), line.y, edge, &row.right);
        if here && focused && row.heading {
            let accent = theme.color(Token::Accent);
            buf.set_style(line, Style::default().fg(accent));
            mark(buf, theme, line);
        } else if row.quiet && !(here && focused) {
            // what is open keeps an edge of saffron when the keys are elsewhere, which a
            // step of tone on its own is too quiet to say
            mark(buf, theme, line);
        }
        if here && focused && !row.heading {
            light(buf, theme, line, ground, row.fill.unwrap_or(theme.color(Token::Accent)));
        } else if !here && row.veiled > 0.0 {
            // the row the keys are on is there from the first frame
            veil(buf, line, theme.paper(), row.veiled);
        }
    }
    let moved = 1.0 - app.motion.fired(&format!("thumb:{name}"));
    thumb(buf, theme, area, offset, total, moved);
    offset
}

/// the edge of a row that is open, or a heading the keys are on
pub(crate) fn mark(buf: &mut Buffer, theme: &Theme, line: Rect) {
    buf[(line.x, line.y)]
        .set_symbol(theme.icons.selection.trim_end())
        .set_fg(theme.color(Token::Accent));
}

/// a thin line along a row, up to `end`
pub fn rule(buf: &mut Buffer, theme: &Theme, x: u16, y: u16, end: u16) {
    let color = theme.color(Token::Border);
    for at in x..end.min(buf.area.right()) {
        write(buf, at, y, end, &[Span::styled("\u{2500}", Style::default().fg(color))]);
    }
}

/// what the thumb of a long list is drawn with
pub const THUMB: &str = "\u{2503}";

/// how far down a long list the window is, on the edge of the list
pub(crate) fn thumb(buf: &mut Buffer, theme: &Theme, area: Rect, offset: usize, total: usize, moved: f32) {
    let height = area.height as usize;
    if total <= height || height < 3 {
        return;
    }
    let tall = (height * height / total).max(1);
    let at = offset * (height - tall) / (total - height);
    // it says how far down the list is to somebody who looks for it, and nothing to anybody
    // else. it is bright while the list is going by, which is when it is looked for
    let color = mix(theme.paper(), theme.color(Token::BorderFocus), 0.5);
    let color = mix(color, theme.color(Token::Accent), moved);
    for row in at..at + tall {
        buf[(area.right() - 1, area.y + row as u16)]
            .set_symbol(THUMB)
            .set_fg(color);
    }
}

/// a run of keys and what they do, the keys brighter than the words
///
/// the hints are written as sentences, `j/k scroll  i type`, with two spaces between
/// one and the next, so they can be read back and searched as words
pub fn keys(theme: &Theme, text: &str) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    for (index, hint) in text.split("  ").filter(|hint| !hint.is_empty()).enumerate() {
        if index > 0 {
            out.push(Span::raw("  "));
        }
        let hint = hint.trim();
        match hint.split_once(' ') {
            Some((key, rest)) => {
                out.push(Span::styled(key.to_owned(), theme.style(Token::Text)));
                out.push(Span::styled(format!(" {rest}"), theme.style(Token::Faint)));
            }
            None => out.push(Span::styled(hint.to_owned(), theme.style(Token::Faint))),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mix_starts_at_one_colour_and_ends_at_the_other() {
        let (a, b) = (Color::Rgb(0, 100, 200), Color::Rgb(100, 0, 200));
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, 0.5), Color::Rgb(50, 50, 200));
        // a colour with no numbers changes over rather than turning into something else
        assert_eq!(mix(Color::Red, a, 0.2), Color::Red);
        assert_eq!(mix(Color::Red, a, 0.8), a);
    }

    #[test]
    fn a_role_colour_nobody_could_read_is_moved_until_they_can() {
        let plane = crate::looks::Look::Koi.color(Token::Bg);
        let text = crate::looks::Look::Koi.color(Token::TextStrong);
        for role in [Color::Rgb(0, 0, 90), Color::Rgb(20, 40, 30), Color::Rgb(120, 0, 0)] {
            assert!(contrast(role, plane) < 4.5);
            assert!(contrast(legible(role, plane, text), plane) >= 4.5, "{role:?}");
        }
        // on the bare terminal it has to read on a black one and on a grey one
        for role in [Color::Rgb(0, 0, 90), Color::Rgb(120, 0, 0), Color::Rgb(90, 90, 90)] {
            let moved = legible(role, Color::Reset, text);
            assert!(contrast(moved, BLACK) >= 4.5 && contrast(moved, GREY) >= 2.5, "{role:?}");
        }
        // and one that already reads is left exactly as it was chosen
        let fine = Color::Rgb(0xf0, 0xc0, 0x60);
        assert_eq!(legible(fine, plane, text), fine);
    }

    #[test]
    fn a_veil_never_fills_the_bare_terminal() {
        let area = Rect::new(0, 0, 2, 1);
        let mut buf = Buffer::empty(area);
        buf[(0, 0)].set_symbol("a").set_fg(Color::Rgb(200, 200, 200));
        for color in [Color::Reset, Color::Rgb(1, 2, 3)] {
            veil(&mut buf, area, color, 0.9);
            assert!((0..2).all(|x| buf[(x, 0)].bg == Color::Reset));
            assert!(rgb(buf[(0, 0)].fg).is_some());
        }
    }

    #[test]
    fn a_list_stays_still_until_the_cursor_nears_its_edge() {
        // forty rows in ten, seen from the top
        let mut at = 0;
        for selected in 0..8 {
            at = window(Some(at), selected, 40, 10);
            assert_eq!(at, 0, "the list moved under a cursor on row {selected}");
        }
        at = window(Some(at), 8, 40, 10);
        assert_eq!(at, 1);
        // and turning round moves the cursor back up through it, not the list
        for selected in (3..8).rev() {
            assert_eq!(window(Some(at), selected, 40, 10), 1);
        }
        assert_eq!(window(Some(at), 2, 40, 10), 0);
    }

    #[test]
    fn a_window_keeps_the_cursor_in_it() {
        for total in [3usize, 10, 40] {
            for rows in [1usize, 5, 12] {
                for selected in 0..total {
                    for was in [None, Some(0), Some(selected), Some(total)] {
                        let from = window(was, selected, total, rows);
                        assert!(
                            selected >= from && selected < from + rows,
                            "{was:?} {selected} {total} {rows}"
                        );
                    }
                }
            }
        }
    }
}
