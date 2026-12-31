//! Popups: a drawer that comes up out of the box, and a card beside a thing.
//!
//! They are janem's. Everything that is a list to look through is a drawer. It stands on the
//! status line where the box was, and the line that filters it is the line that was the box,
//! so whatever is being typed is typed in the same place and the list grows up out of it.
//! What is about something on screen opens beside it instead: what acts on a message opens
//! under that message, and a menu that was clicked for opens where the click was.

use joney_protocol::Command;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::text::fit_keys;
use super::{cell_width, fit, hit, person, pointed, warm, wrap};
use crate::app::{App, Hit};
use crate::looks::{Look, hex};
use crate::paint::{self, Row};
use crate::popup::{ACROSS, Act, Kind, Popup, Row as Entry};
use crate::theme::{Theme, Token};

/// how wide one emoji is in the grid of them, and the grid with its frame and margins
const EMOJI: u16 = 5;
const GRID: u16 = ACROSS as u16 * EMOJI + 6;

/// what a popup is called between frames
pub(super) fn name(popup: &Popup) -> String {
    format!("popup:{:?}:{}", popup.kind, popup.title)
}

/// the message a popup is about, if it is about one
fn about(popup: &Popup) -> Option<&str> {
    popup.rows.iter().find_map(|row| match &row.act {
        Act::React(id, _) | Act::Reply(id) | Act::Retry(id) => Some(id.as_str()),
        Act::Send(command) => told(command),
        Act::Ask { then, .. } => told(then),
        _ => None,
    })
}

fn told(command: &Command) -> Option<&str> {
    match command {
        Command::DeleteLocal { message_id, .. } | Command::Revoke { message_id, .. } => Some(message_id),
        _ => None,
    }
}

/// where the message a popup is about is on screen
fn message_rows(app: &App, popup: &Popup) -> Option<Rect> {
    let id = about(popup)?;
    let hits = app.hits.borrow();
    let spot = hits.iter().find_map(|(spot, what)| matches!(what, Hit::Message(one) if one == id).then_some(*spot));
    spot.filter(|spot| spot.height > 0)
}

/// what a popup is laid over: the conversation, or the whole window when that is so narrow
/// that the conversation is not on it, or is still sliding in
fn pane(app: &App) -> Rect {
    let regions = app.regions.get();
    let whole = Rect { height: regions.window.height.saturating_sub(1), ..regions.window };
    if regions.window.width < 60 || regions.talk.width < 30 { whole } else { regions.talk }
}

/// how wide a popup is, and whether it is a drawer
fn shape(app: &App, popup: &Popup, area: Rect) -> (u16, bool) {
    let pane = pane(app);
    let least = |wide: u16| wide.min(pane.width);
    if message_rows(app, popup).is_some() {
        // a pane that is hardly wider than the card is covered from side to side
        return (if pane.width < 54 { pane.width } else { 50 }, false);
    }
    if popup.is_grid() {
        return (least(GRID), true);
    }
    if popup.kind == Kind::Menu && popup.near.is_some() {
        let label = |row: &Entry| cell_width(&row.label) + cell_width(&row.detail) + 4;
        let wide = popup.rows.iter().map(label).max().unwrap_or(0).max(cell_width(&popup.title) + cell_width(hints(&popup.kind)) + 5);
        return ((wide as u16 + 4).clamp(30, 46).min(area.width), false);
    }
    // where the conversation is narrow because the people are out, it goes over them as well
    (if pane.width < 66 { area.right() - pane.x } else { pane.width }, true)
}

/// where a popup goes, once it is known how big it is
fn place(app: &App, popup: &Popup, (wide, tall): (u16, u16), drawer: bool, area: Rect) -> Rect {
    let pane = pane(app);
    let mut card = Rect { x: pane.x, y: pane.bottom().saturating_sub(tall), width: wide, height: tall };
    if drawer {
        return card;
    }
    if let Some(rows) = message_rows(app, popup) {
        // under what it is about, on the side that is on
        if rows.x > pane.x + 8 && rows.right() + 4 >= pane.right() {
            card.x = pane.right() - wide;
        }
        if rows.bottom() + 1 + tall <= pane.bottom() {
            card.y = rows.bottom();
        } else if rows.y >= pane.y + tall {
            card.y = rows.y - tall;
        }
    } else if let Some((x, y)) = popup.near {
        card.x = x.min(area.right().saturating_sub(wide));
        card.y = y.min(area.bottom().saturating_sub(tall + 1));
    }
    card
}

/// a popup as it was last drawn, and where
#[derive(Debug)]
pub(crate) struct Leaving {
    page: Buffer,
    card: Rect,
    name: String,
    /// how much of it was open when it came: a popup that takes the place of another starts
    /// from the size of that one
    start: f32,
    /// how many rows at the end of it are there whatever has opened
    fixed: u16,
    upward: bool,
}

impl Leaving {
    /// lay as much of the popup on the screen as is open, and say where that is
    fn lay(&self, buf: &mut Buffer, open: f32) -> Rect {
        let (card, tall) = (self.card, self.card.height);
        let shown = ((tall as f32 * (self.start + (1.0 - self.start) * open)).round() as u16).clamp((self.fixed + 2).min(tall), tall);
        for row in 0..shown {
            // the last rows are there from the first frame - the edge of a card, the line to
            // type in of a drawer - and the title and the picked row come out from behind them
            let from = if row + self.fixed >= shown { tall - shown + row } else { row };
            let y = if self.upward { card.bottom() - shown + row } else { card.y + row };
            for x in 0..card.width {
                buf[(card.x + x, y)] = self.page[(x, from)].clone();
            }
        }
        Rect { y: if self.upward { card.bottom() - shown } else { card.y }, height: shown, ..card }
    }
}

/// the popup that was here goes back the way it came. nothing waits for it: the keys are
/// already in the pane under it
pub(super) fn leave(buf: &mut Buffer, app: &App, area: Rect) {
    let mut last = app.leaving.borrow_mut();
    let Some(gone) = last.as_mut() else { return };
    let left = 1.0 - app.motion.enter("leaving", 130.0);
    if left <= 0.0 || !app.motion.on() || gone.card.intersection(area) != gone.card {
        *last = None;
        return;
    }
    gone.start = 0.35;
    // only what is left of it fades. what it has let go of is the room, coming back
    let rest = gone.lay(buf, left);
    paint::veil(buf, rest, app.theme.paper(), (1.0 - left) * 0.8);
}

/// the keys that work in a popup
fn hints(kind: &Kind) -> &'static str {
    match kind {
        Kind::Themes { .. } => "Enter keep it   \u{2191}\u{2193} try one on   Esc put the old one back",
        Kind::Help => "Esc close",
        Kind::Find => "Enter search, then copy   Esc close",
        Kind::Attach => "Enter send   Esc close",
        Kind::Phone => "Enter get a code   Esc close",
        Kind::Menu | Kind::Confirm => "Enter pick   Esc close",
        _ => "Enter pick   \u{2191}\u{2193} move   Esc close",
    }
}

/// how many rows of a list a drawer has at the most
const fn most_rows(kind: &Kind) -> usize {
    match kind {
        // the look is what is being looked at, so most of the room is left to it
        Kind::Themes { .. } => 11,
        Kind::Emoji => 8,
        Kind::Help => 40,
        _ => 16,
    }
}

/// draw the popup that is open
pub(super) fn draw(buf: &mut Buffer, app: &App, popup: &Popup, area: Rect) {
    let theme = &app.theme;
    let name = name(popup);
    let items = popup.showing();
    let (wide, drawer) = shape(app, popup, area);
    let room = usize::from(wide.saturating_sub(5));
    let grid = popup.is_grid();
    let across = if grid { ACROSS } else { 1 };
    let lines = items.len().div_ceil(across);

    // a list with nothing in it says why
    let empty = if items.is_empty() && !popup.rows.is_empty() { wrap("Nothing matches that.", room) } else { Vec::new() };
    let note = if popup.note.is_empty() { Vec::new() } else { wrap(&popup.note, room) };

    let most = pane(app).height.saturating_sub(1).min((area.height * 4 / 5).max(22));
    // in a very short window the list comes before the keys that work on it
    let short = most < 9;
    let hint = if short { String::new() } else { fit_keys(hints(&popup.kind), "   ", room) };
    let hint_wide = cell_width(&hint);
    let wanted = popup.rows.len().div_ceil(across).min(most_rows(&popup.kind));
    let counted = if lines > wanted { 12 } else { 0 };
    // the keys share the title's row when they both fit and get one of their own when not
    let stacked = !short && cell_width(&popup.title) + hint_wide + 5 + counted > room;
    let field = popup.field.is_some();
    // the top edge, the title, the keys, a row of air; then what there is to say and the
    // list; then either the line to type in with its edges or one row to end on
    let head = if short { 2 } else { 3 + u16::from(stacked) };
    let foot = if field { 3 } else { 1 };
    let said = if note.is_empty() { 0 } else { note.len() as u16 + u16::from(!popup.rows.is_empty()) };
    let said = said.min(most.saturating_sub(head + foot + 1));
    let tall = (wanted.max(empty.len()) as u16).saturating_add(head + foot + said).min(most);
    let card = place(app, popup, (wide, tall), drawer, area).intersection(area);
    if card.width != wide || card.height != tall || wide < 12 || tall < 4 {
        return;
    }
    hit(app, card, Hit::Popup);

    // the card is drawn whole on a sheet of its own, then as much of it as has opened is
    // laid on the screen
    let sheet = Rect { x: 0, y: 0, width: wide, height: tall };
    let mut page = Buffer::empty(sheet);
    paint::frame(&mut page, theme, sheet, theme.color(Token::BorderFocus));
    let (left, right) = (3, wide - 2);
    let list = Rect { x: 1, y: head + said, width: wide - 2, height: tall.saturating_sub(head + foot + said) };
    let keys_at = if stacked { left } else { right - hint_wide as u16 };
    let mut spans = Vec::new();
    for (index, part) in hint.split("   ").enumerate() {
        if index > 0 {
            spans.push(Span::raw("   "));
        }
        spans.extend(paint::keys(theme, part));
    }
    paint::write(&mut page, keys_at, 1 + u16::from(stacked), wide, &spans);
    let end = if stacked { right } else { keys_at.saturating_sub(2) };
    // a list longer than its box says where in itself it is
    let position = if lines > usize::from(list.height) && !grid && !items.is_empty() {
        format!("{} of {}", popup.at.min(items.len() - 1) + 1, items.len())
    } else {
        String::new()
    };
    let title_room = usize::from(end.saturating_sub(left)).saturating_sub(cell_width(&position) + 2);
    let heading = [
        Span::styled(fit(&popup.title, title_room), theme.bold(Token::TextStrong)),
        Span::styled(format!("  {position}"), theme.style(Token::Faint)),
    ];
    paint::write(&mut page, left, 1, end, &heading);
    let quiet = |page: &mut Buffer, y: u16, line: &str| {
        paint::write(page, left, y, right, &[Span::styled(line.to_owned(), theme.style(Token::Muted))]);
    };
    for (at, line) in note.iter().enumerate().take(said.into()) {
        quiet(&mut page, head + at as u16, line);
    }
    for (at, line) in empty.iter().enumerate().take(list.height.into()) {
        quiet(&mut page, list.y + at as u16, line);
    }
    if grid {
        emoji(&mut page, app, popup, &items, list, card);
    } else if !items.is_empty() {
        let rows = rows(theme, popup, &items, room);
        let selected = (popup.kind != Kind::Help).then(|| popup.at.min(items.len() - 1));
        let offset = paint::list(&mut page, app, &name, list, &rows, selected, true, theme.color(Token::Overlay));
        // how far down the list is goes on the frame itself, not on a second line beside it
        for y in list.top()..list.bottom() {
            if page[(list.right() - 1, y)].symbol() == paint::THUMB {
                page[(list.right() - 1, y)].set_symbol(" ");
                page[(list.right(), y)].set_symbol(paint::THUMB).set_fg(theme.color(Token::Accent));
            }
        }
        if popup.kind != Kind::Help {
            for at in offset..rows.len().min(offset + usize::from(list.height)) {
                let y = list.y + (at - offset) as u16;
                let spot = Rect { x: card.x + list.x, y: card.y + y, width: list.width, height: 1 };
                if pointed(app, spot) && selected != Some(at) {
                    warm(&mut page, theme, Rect { y, height: 1, ..list });
                }
                hit(app, spot, Hit::PopupRow(at));
            }
        }
    }
    if field {
        typing_line(&mut page, theme, popup, sheet);
    }

    // up out of the box, or out from the edge nearest what it is about, the words coming
    // up as it does
    let open = app.motion.enter(&name, 170.0);
    let inner = Rect { x: 1, y: 1, width: wide - 2, height: list.bottom().saturating_sub(1) };
    paint::veil(&mut page, inner, theme.paper(), 1.0 - open);
    let fixed = if drawer { foot } else { 1 };
    let upward = drawer || message_rows(app, popup).is_some_and(|rows| card.bottom() <= rows.y);
    let start = match app.leaving.take() {
        Some(last) if last.name == name => last.start,
        Some(last) => (f32::from(last.card.height) / f32::from(tall)).clamp(0.35, 1.0),
        None => 0.35,
    };
    let sheet = Leaving { page, card, name, start, fixed, upward };
    sheet.lay(buf, open);
    if app.motion.on() {
        app.leaving.replace(Some(sheet));
    }
}

/// lay the entries of a popup out as rows
fn rows(theme: &Theme, popup: &Popup, items: &[&Entry], room: usize) -> Vec<Row<'static>> {
    let help = popup.kind == Kind::Help;
    let look = matches!(popup.kind, Kind::Themes { .. });
    // the second column starts in one place, so it can be read down as well as across. it
    // comes from the whole list, so it does not shuffle while somebody types
    let first = |row: &Entry| cell_width(if help { &row.detail } else { &row.label });
    let swatch = if look { 7 } else { 0 };
    let column = (popup.rows.iter().map(first).max().unwrap_or(0) + swatch).min(room * 6 / 10);
    let columns = help || look || popup.kind == Kind::Contacts;
    let needle = popup.field.as_ref().map(|field| field.text.trim().to_lowercase()).unwrap_or_default();
    let mut out = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let here = index == popup.at && !help;
        let plain = if here { theme.bold(Token::TextStrong) } else { theme.style(Token::Text) };
        let (words, more) = if help { (&item.detail, &item.label) } else { (&item.label, &item.detail) };
        let mut right = Vec::new();
        if !columns && !more.is_empty() {
            right.push(Span::styled(fit(more, room / 2), theme.style(if here { Token::Text } else { Token::Muted })));
            right.push(Span::raw(" "));
        }
        let label_room = if columns { column } else { room.saturating_sub(paint::width_of(&right) + 1) };
        let words = fit(words, label_room.saturating_sub(swatch));
        let mut left: Vec<Span<'static>> = Vec::new();
        if look && let Act::Theme(at) = &item.act {
            // a look shows the colours it is made of
            let pigments = Look::ALL[*at].recipe().pigments;
            left.extend(pigments.iter().map(|pigment| Span::styled("\u{2588}", Style::default().fg(hex(*pigment)))));
            left.push(Span::raw(" ".repeat(swatch.saturating_sub(pigments.len()))));
        }
        let person_here = match &item.act {
            Act::Open { jid, .. } | Act::ForwardTo { to: jid, .. } => Some(person(theme, jid)),
            _ => None,
        };
        let lit = if popup.kind == Kind::Find || !words.is_ascii() || needle.is_empty() { None } else { words.to_lowercase().find(&needle) };
        if let Some(at) = lit {
            // the part of the name that was typed, lit up
            let (before, rest) = words.split_at(at);
            let (typed, after) = rest.split_at(needle.len());
            left.push(Span::styled(before.to_owned(), plain));
            left.push(Span::styled(typed.to_owned(), theme.bold(Token::Accent)));
            left.push(Span::styled(after.to_owned(), plain));
        } else {
            left.push(Span::styled(
                words,
                match person_here {
                    _ if item.grave => theme.bold(Token::Danger),
                    _ if help => theme.bold(Token::TextStrong),
                    Some(color) => Style::default().fg(color),
                    None => plain,
                },
            ));
        }
        if columns && !more.is_empty() {
            let used = paint::width_of(&left);
            left.push(Span::raw(" ".repeat((column + 2).saturating_sub(used).max(2))));
            let used = paint::width_of(&left);
            let token = if help { Token::Text } else { Token::Muted };
            left.push(Span::styled(fit(more, room.saturating_sub(used)), theme.style(token)));
        }
        out.push(Row {
            left,
            right,
            key: format!("{}:{index}", item.label),
            // the row that takes something away is not the colour of one that does not
            fill: item.grave.then(|| theme.color(Token::Danger)),
            ..Row::default()
        });
    }
    out
}

/// the emoji, eight across
fn emoji(page: &mut Buffer, app: &App, popup: &Popup, items: &[&Entry], list: Rect, card: Rect) {
    let theme = &app.theme;
    let height = usize::from(list.height);
    let lines = items.len().div_ceil(ACROSS);
    let top = (popup.at / ACROSS).saturating_sub(height / 2).min(lines.saturating_sub(height));
    let wash = theme.wash(theme.color(Token::Accent), theme.color(Token::TextStrong), 0.4);
    for (at, item) in items.iter().enumerate().skip(top * ACROSS).take(height * ACROSS) {
        let (x, y) = (list.x + 1 + (at % ACROSS) as u16 * EMOJI, list.y + (at / ACROSS - top) as u16);
        let spot = Rect { x: card.x + x, y: card.y + y, width: EMOJI, height: 1 };
        let ground = Rect { x, y, width: EMOJI, height: 1 };
        if at == popup.at {
            paint::tint(page, ground, wash);
        } else if pointed(app, spot) {
            warm(page, theme, ground);
        }
        paint::write(page, x + 1, y, list.right(), &[Span::styled(item.label.clone(), theme.style(Token::Text))]);
        hit(app, spot, Hit::PopupRow(at));
    }
}

/// the line that is typed in: the foot of the card, edged in the colour of where the keys are
fn typing_line(page: &mut Buffer, theme: &Theme, popup: &Popup, card: Rect) {
    let Some(field) = &popup.field else { return };
    let area = Rect { y: card.bottom() - 3, height: 3, ..card };
    paint::shelf(page, theme, card, area.y, theme.color(Token::Accent));
    let (y, end) = (area.y + 1, area.right() - 1);
    // the end being typed at is the end that is kept in sight
    let mut before = &field.text[..field.at];
    while cell_width(before) > usize::from(area.width) - 7 {
        before = &before[before.chars().next().map_or(0, char::len_utf8)..];
    }
    let words = theme.style(Token::Text);
    let at = paint::write(page, area.x + 3, y, end, &[Span::styled(before.to_owned(), words)]);
    paint::write(page, at, y, end, &[Span::styled(field.text[field.at..].to_owned(), words)]);
    page[(at, y)].set_style(super::write::cursor(theme));
    if field.text.is_empty() {
        let quiet = theme.style(Token::Faint).add_modifier(Modifier::ITALIC);
        let hint = fit(popup.placeholder, usize::from(end - at).saturating_sub(2));
        paint::write(page, at + 1, y, end, &[Span::styled(hint, quiet)]);
    }
}
