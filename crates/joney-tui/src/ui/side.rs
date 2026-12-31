//! The chats, down the left: joney's name and what there is to do, the search, the three
//! pills under it, and everybody there is. It is laid out like WhatsApp Web's.

use joney_protocol::{Chat, ChatPresenceState, PreviewKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::glass::{Pane, Shape};
use super::{Key, button, cell_width, fit, hit, over, picture, talk, wrap};
use crate::app::{App, Filter, Focus, Hit, chat_time, muted};
use crate::paint;
use crate::popup::Act;
use crate::theme::Token;

/// the line down one side of a list, between it and the pane beside it. the row that is
/// filled stops at it
fn edge(buf: &mut Buffer, app: &App, area: Rect, x: u16, pane: &str, keys: bool) {
    let theme = &app.theme;
    // quiet enough to divide without being looked at
    let color = paint::mix(theme.paper(), theme.color(Token::Border), 0.45);
    // when the keys come to a list a light goes down the side of it, once
    let run = app.motion.to(&format!("edge:{pane}"), f32::from(keys), if keys { 520.0 } else { 0.0 });
    let run = if keys && run < 1.0 { Some(run) } else { None };
    for y in area.top()..area.bottom() {
        let color = run.map_or(color, |run| {
            let far = (f32::from(y - area.y) - run * f32::from(area.height)).abs();
            let near = (1.0 - far / (f32::from(area.height) / 4.0)).max(0.0);
            paint::mix(color, theme.color(Token::Accent), near * (1.0 - run * run))
        });
        let cell = &mut buf[(x, y)];
        // the thumb of a long list runs on the same line and is what that part of it says
        if cell.symbol() != paint::THUMB {
            cell.reset();
            cell.set_symbol(paint::upright()).set_fg(color).set_bg(theme.color(Token::Surface));
        }
    }
}

pub(super) fn chats(buf: &mut Buffer, app: &App, area: Rect) {
    let theme = &app.theme;
    let focused = app.focus == Focus::List && app.popup.is_none();
    let air = u16::from(area.height >= super::grid::AIRY);
    let mut y = area.y + air;

    let mark = theme.look().recipe().mark;
    paint::write(buf, area.x + 2, y, area.right(), &[Span::styled(format!("{mark} joney"), theme.bold(Token::Accent))]);
    let menu = area.right().saturating_sub(10);
    button(buf, app, (menu, y), " Menu ", Key::Plain, Hit::Do(Act::MainMenu));
    button(buf, app, (menu.saturating_sub(9), y), " + New ", Key::Plain, Hit::Do(Act::NewChat));
    y += 1 + air;
    search(buf, app, Rect::new(area.x + 1, y, area.width - 3, 1), focused);
    y += 1 + air;

    let unread = app.chats.iter().filter(|chat| chat.unread && !chat.archived).count();
    let mut x = area.x + 1;
    for (filter, words) in [
        (Filter::All, " All ".to_owned()),
        (Filter::Unread, if unread > 0 { format!(" Unread {unread} ") } else { " Unread ".into() }),
        (Filter::Groups, " Groups ".into()),
    ] {
        if x + cell_width(&words) as u16 + 3 <= area.right() {
            let key = if app.filter == filter { Key::Lit } else { Key::Plain };
            x = button(buf, app, (x, y), &words, key, Hit::Filter(filter));
        }
    }
    y += 1;
    let list = Rect { y, height: area.bottom().saturating_sub(y), ..area };
    rows(buf, app, list, if air > 0 { 3 } else { 2 }, focused);
    edge(buf, app, area, area.right() - 1, "chats", focused);
}

/// the line a search is typed on
fn search(buf: &mut Buffer, app: &App, area: Rect, focused: bool) {
    let theme = &app.theme;
    let query = &app.query;
    let lit = app.motion.to("search", f32::from(focused || over(app, area)), 140.0);
    let tint = paint::mix(talk::tints(theme)[1], theme.color(Token::Accent), lit * 0.16);
    app.panes.borrow_mut().push(Pane { x: area.x + 1, y: area.y, wide: area.width - 2, tint, thick: 0.8, shape: Shape::Row });
    hit(app, area, Hit::Search);
    let end = area.right() - 1;
    let mut x = area.x + 2;
    // the end being typed at is the end that is kept in sight
    let room = usize::from(end.saturating_sub(x + 1));
    let mut before = &query.text[..query.at];
    while cell_width(before) > room {
        before = &before[before.chars().next().map_or(0, char::len_utf8)..];
    }
    let words = theme.style(Token::TextStrong);
    x = paint::write(buf, x, area.y, end, &[Span::styled(before.to_owned(), words)]);
    paint::write(buf, x, area.y, end, &[Span::styled(query.text[query.at..].to_owned(), words)]);
    if query.text.is_empty() {
        let said = if focused { "Type a name to search" } else { "Search" };
        paint::write(buf, x + u16::from(focused), area.y, end, &[Span::styled(said, theme.style(Token::Muted))]);
    }
    if focused {
        buf[(x, area.y)].set_style(super::write::cursor(theme));
    }
}

/// everybody there is, two rows each, and a row between them where there is room for one
fn rows(buf: &mut Buffer, app: &App, area: Rect, pitch: u16, focused: bool) {
    let theme = &app.theme;
    let chats = app.visible();
    if chats.is_empty() {
        return nobody(buf, app, Rect { y: area.y + 1, height: area.height.saturating_sub(1), ..area });
    }
    let lead = pitch - 2;
    let fits = (area.height.saturating_sub(lead) / pitch).max(1);
    let at = app.cursor_at(&chats);
    // a page here is so many chats and not so many rows
    let page = Rect { height: fits, ..area };
    let top = paint::offset(app, "chats", Some(at), chats.len(), page);
    if app.list_offsets.borrow_mut().insert("chats".into(), top).is_some_and(|was| was != top) {
        app.motion.fire("thumb:chats", 900.0);
    }
    let now = chrono::Utc::now().timestamp_millis();
    let accent = theme.color(Token::Accent);
    let wash = theme.wash(accent, theme.color(Token::TextStrong), 0.32);
    for (index, chat) in chats.iter().enumerate().skip(top).take(fits.into()) {
        // one that goes up the list because something was said slides there
        let slide = app.motion.to(&format!("at:{}", chat.jid), index as f32, 190.0) - index as f32;
        let y = i32::from(area.y + lead) + (index - top) as i32 * i32::from(pitch) + (slide * f32::from(pitch)).round() as i32;
        if y < i32::from(area.y) || y + 2 > i32::from(area.bottom()) {
            continue;
        }
        let spot = Rect { y: y as u16, height: 2, width: area.width - 1, ..area };
        let open = app.open.as_ref().is_some_and(|open| open.jid == chat.jid);
        let chosen = focused && index == at;
        let goal = if chosen { 1.0 } else if open { 0.75 } else if over(app, spot) { 0.35 } else { 0.0 };
        // up at once, down slowly
        let glow = app.motion.to(&format!("lit:{}", chat.jid), goal, if goal > 0.0 { 0.0 } else { 220.0 });
        if glow > 0.02 {
            let lay = |y: u16, shape: Shape| {
                if y >= area.y && y < area.bottom() {
                    app.panes.borrow_mut().push(Pane { x: spot.x, y, wide: spot.width, tint: wash, thick: 0.85 * glow, shape });
                }
            };
            lay(spot.y, Shape::Flat);
            lay(spot.y + 1, Shape::Flat);
            if lead > 0 {
                lay(spot.y - 1, Shape::Over);
                lay(spot.y + 2, Shape::Under);
            }
        }
        if chosen || open {
            let ink = if chosen { accent } else { theme.color(Token::AccentDim) };
            for y in spot.top()..spot.bottom() {
                buf[(spot.x, y)].set_symbol("\u{258c}").set_fg(ink);
            }
        }
        chat_row(buf, app, spot, chat, open, now);
        hit(app, spot, Hit::Chat(chat.jid.clone()));
    }
    let moved = 1.0 - app.motion.fired("thumb:chats");
    paint::thumb(buf, theme, Rect { height: fits * pitch, ..area }.intersection(area), top * usize::from(pitch), chats.len() * usize::from(pitch), moved);
}

fn chat_row(buf: &mut Buffer, app: &App, area: Rect, chat: &Chat, open: bool, now: i64) {
    let theme = &app.theme;
    let quiet = muted(chat, now);
    picture(buf, app, (area.x + 2, area.y), &chat.jid, &chat.name);
    let left = area.x + 8;
    let right = area.right() - 1;
    let time = chat_time(chat.last_message_at, now);
    let from = right.saturating_sub(cell_width(&time) as u16);
    let token = if chat.unread && !quiet { Token::Accent } else { Token::Muted };
    paint::write(buf, from, area.y, right, &[Span::styled(time, theme.style(token))]);
    // a name brightens as it goes unread rather than blinking on
    let loud = app.motion.to(&format!("loud:{}", chat.jid), f32::from(chat.unread || open), 400.0);
    let mut style = Style::default().fg(paint::mix(theme.color(Token::Text), theme.color(Token::Unread), loud));
    if chat.unread || open {
        style = style.add_modifier(Modifier::BOLD);
    }
    let name = fit(&chat.name, from.saturating_sub(left + 1).into());
    paint::write(buf, left, area.y, from, &[Span::styled(name, style)]);

    // from the right: the count, then the little marks
    let y = area.y + 1;
    let mut end = right;
    if chat.unread {
        let said = match chat.unread_count.unwrap_or(0) {
            0 => " ".to_owned(),
            count if count > 99 => "99+".into(),
            count => count.to_string(),
        };
        let count = chat.unread_count.unwrap_or(0) as f32;
        let fresh = (count - app.motion.to(&format!("badge:{}", chat.jid), count, 700.0)).abs().min(1.0);
        let ground = paint::mix(theme.color(if quiet { Token::Faint } else { Token::Accent }), theme.color(Token::TextStrong), fresh);
        let wide = cell_width(&said) as u16;
        end = end.saturating_sub(wide + 1);
        let ink = paint::legible(theme.paper(), ground, theme.color(Token::TextStrong));
        paint::write(buf, end, y, right, &[Span::styled(said, Style::default().fg(ink).add_modifier(Modifier::BOLD))]);
        app.panes.borrow_mut().push(Pane { x: end, y, wide, tint: ground, thick: 1.0, shape: Shape::Row });
        end -= 2;
    }
    for (on, mark) in [(chat.pinned, "\u{1f4cc}"), (quiet, "\u{1f515}")] {
        if on {
            end = end.saturating_sub(2);
            paint::write(buf, end, y, end + 2, &[Span::styled(mark, theme.style(Token::Muted))]);
            end = end.saturating_sub(1);
        }
    }
    let (words, style) = if let Some((state, _)) = app.typing.get(&chat.jid) {
        (if *state == ChatPresenceState::Recording { "recording\u{2026}" } else { "typing\u{2026}" }.to_owned(), theme.style(Token::Ok))
    } else if let Some(draft) = &chat.draft {
        (format!("Draft: {}", joney_protocol::one_line(draft, 80)), theme.style(Token::Accent))
    } else {
        (preview(chat), theme.style(if chat.unread { Token::Text } else { Token::Muted }))
    };
    paint::write(buf, left, y, end, &[Span::styled(fit(&words, end.saturating_sub(left).into()), style)]);
}

/// why there are no chats in the list
fn nobody(buf: &mut Buffer, app: &App, area: Rect) {
    let said = if !app.loaded {
        "Getting your chats\u{2026}"
    } else if !app.query.text.trim().is_empty() {
        "No chat has that name. Ctrl+N looks in your contacts."
    } else {
        match app.filter {
            Filter::Unread => "You're all caught up.",
            Filter::Groups => "You aren't in any groups yet.",
            Filter::All => "No chats yet. Ctrl+N starts one.",
        }
    };
    for (at, line) in wrap(said, usize::from(area.width).saturating_sub(5)).into_iter().enumerate() {
        let y = area.y + at as u16;
        if y < area.bottom() {
            paint::write(buf, area.x + 2, y, area.right(), &[Span::styled(line, app.theme.style(Token::Muted))]);
        }
    }
}

/// The last thing said, with a picture of what it was when it was not words.
fn preview(chat: &Chat) -> String {
    let words = chat.preview.clone().unwrap_or_default();
    let icon = match chat.preview_kind {
        Some(PreviewKind::Image) => "📷 ",
        Some(PreviewKind::Video | PreviewKind::Gif) => "🎥 ",
        Some(PreviewKind::Audio) => "🎵 ",
        Some(PreviewKind::Voice) => "🎤 ",
        Some(PreviewKind::Document) => "📄 ",
        Some(PreviewKind::Location) => "📍 ",
        Some(PreviewKind::Contact) => "👤 ",
        Some(PreviewKind::Poll) => "📊 ",
        Some(PreviewKind::Call) => "📞 ",
        _ => return words,
    };
    // a file is called what it is called; everything else starts like a sentence
    let mut letters = words.chars();
    match letters.next() {
        Some(first) if chat.preview_kind != Some(PreviewKind::Document) => {
            format!("{icon}{}{}", first.to_uppercase(), letters.as_str())
        }
        _ => format!("{icon}{words}"),
    }
}
