//! The chats, down the left.

use joney_protocol::{Chat, ChatPresenceState, PreviewKind};
use ratatui::layout::Rect;

use super::{AIRY, BOLD, PANE, PLAIN, Pen, middle, muted};
use crate::app::{Filter, Focus, Hit, chat_time};
use crate::color::Rgb;
use crate::popup::Act;
use crate::text::{clip, width};

pub fn draw(pen: &mut Pen, area: Rect) {
    let (app, s) = (pen.app, pen.s);
    let airy = area.height >= AIRY;
    let air = u16::from(airy);
    let mut y = area.y + air;

    pen.put(area.x + 2, y, 10, "joney", s.accent, BOLD);
    let menu = area.right().saturating_sub(9);
    pen.button(menu, y, " Menu ", s.panel, Act::MainMenu);
    pen.button(menu.saturating_sub(10), y, " + New ", s.panel, Act::NewChat);
    y += 1 + air;

    search(pen, Rect::new(area.x + 1, y, area.width - 2, 1));
    y += 1 + air;

    let unread = app.chats.iter().filter(|c| c.unread && !c.archived).count();
    let mut x = area.x + 1;
    let mut pills = vec![
        (Filter::All, " All ".to_owned()),
        (Filter::Unread, if unread > 0 { format!(" Unread {unread} ") } else { " Unread ".into() }),
        (Filter::Groups, " Groups ".into()),
    ];
    // A label filter is a fourth pill, and only while it is in force: the row
    // stays three fixed pills plus the one that is doing something.
    if let Filter::Label(id, name) = &app.filter {
        pills.push((Filter::Label(id.clone(), name.clone()), format!(" {name} ")));
    }
    for (filter, words) in pills {
        let spot = Rect::new(x, y, width(&words) as u16 + 2, 1);
        let (ink, ground) = match (app.filter == filter, pen.over(spot)) {
            (true, _) => (s.on_accent, s.accent),
            (_, true) => (s.text, s.select),
            _ => (s.dim, s.panel),
        };
        pen.pill(x, y, &words, ink, ground, PLAIN);
        pen.hit(spot, Hit::Filter(filter));
        x = spot.right();
    }
    y += 1;
    // A label filter says which label is in force, in the same words as its pill,
    // so the line and the pill cannot disagree.
    if let Filter::Label(_, name) = &app.filter {
        let room = usize::from(area.width).saturating_sub(4);
        pen.put(area.x + 2, y, room, &clip(&format!("label: {name}"), room), s.dim, PLAIN);
        y += 1;
    }
    rows(pen, Rect { y, height: area.bottom().saturating_sub(y), ..area }, if airy { 3 } else { 2 });
}

fn search(pen: &mut Pen, area: Rect) {
    let (app, s) = (pen.app, pen.s);
    let here = app.focus == Focus::List;
    let ground = if pen.over(area) { s.hover } else { s.panel };
    let inner = pen.panel(area, ground);
    pen.hit(area, Hit::Search);
    let room = usize::from(inner.width).saturating_sub(2);
    let before = &app.query.text[..app.query.at];
    // the end being typed at is the end that is kept in sight
    let skip = width(before).saturating_sub(room.saturating_sub(1));
    if app.query.text.is_empty() {
        pen.put(inner.x + 1, inner.y, room, if here { "Type a name to search" } else { "Search" }, s.dim, PLAIN);
    } else {
        let mut lost = 0;
        let shown: String = app.query.text.chars().skip_while(|c| {
            lost += width(c.encode_utf8(&mut [0; 4]));
            lost <= skip
        }).collect();
        pen.put(inner.x + 1, inner.y, room, &shown, s.text, PLAIN);
    }
    if here {
        pen.cursor = Some((inner.x + 1 + (width(before) - skip.min(width(before))) as u16, inner.y));
    }
}

fn rows(pen: &mut Pen, area: Rect, pitch: u16) {
    let (app, s) = (pen.app, pen.s);
    let chats = app.visible();
    if chats.is_empty() {
        let words: &[&str] = match () {
            () if !app.loaded => &["Getting your chats…"],
            () if !app.query.text.trim().is_empty() => &["No chat has that name.", "Ctrl+N looks in your contacts."],
            () if app.filter == Filter::Unread => &["You're all caught up."],
            () if app.filter == Filter::Groups => &["You aren't in any groups yet."],
            () => &["No chats yet.", "Ctrl+N starts one."],
        };
        for (i, line) in words.iter().enumerate() {
            middle(pen, area, area.y + 3 + i as u16, line, s.dim, PLAIN);
        }
        return;
    }
    // with room for it, a row of cells between two chats is half one and half the other
    let lead = pitch - 2;
    let fits = usize::from(area.height.saturating_sub(lead) / pitch).max(1);
    let at = app.cursor_at(&chats);
    let mut top = app.list_top.get();
    let moved = *app.list_at.borrow() != app.cursor;
    if moved {
        app.list_at.replace(app.cursor.clone());
        top = top.clamp((at + 1).saturating_sub(fits), at);
    }
    top = top.min(chats.len().saturating_sub(fits));
    app.list_top.set(top);

    let mut above = None;
    for (i, chat) in chats.iter().skip(top).take(fits).enumerate() {
        let y = area.y + lead + i as u16 * pitch;
        let spot = Rect::new(area.x, y, area.width, 2);
        let open = app.open.as_ref().is_some_and(|o| o.jid == chat.jid);
        let chosen = app.focus == Focus::List && app.cursor.as_ref() == Some(&chat.jid);
        let ground = match (open || chosen, pen.over(spot)) {
            (true, _) => Some((s.select, PANE)),
            (_, true) => Some((s.hover, PANE)),
            _ => None,
        };
        if let Some((tint, thick)) = ground {
            pen.glass(spot, tint, thick);
        }
        if lead > 0 {
            between(pen, area, y - 1, above, ground);
        }
        if chosen {
            pen.mark(area.x, y, "▌", s.accent);
            pen.mark(area.x, y + 1, "▌", s.accent);
        }
        row(pen, spot, chat);
        pen.hit(spot, Hit::Chat(chat.jid.clone()));
        above = ground;
    }
    let end = area.y + lead + fits.min(chats.len() - top) as u16 * pitch - lead;
    if lead > 0 && end < area.bottom() {
        between(pen, area, end, above, None);
    }
}

/// The row between two chats, half of it lit with the one above and half with the one below.
fn between(pen: &mut Pen, area: Rect, y: u16, above: Option<(Rgb, f32)>, below: Option<(Rgb, f32)>) {
    for x in area.left()..area.right() {
        match (above, below) {
            (Some(tint), rest) => pen.edge(x, y, "▀", tint, rest),
            (None, Some(tint)) => pen.edge(x, y, "▄", tint, None),
            (None, None) => {}
        }
    }
}

fn row(pen: &mut Pen, area: Rect, chat: &Chat) {
    let (app, s) = (pen.app, pen.s);
    pen.avatar(area.x + 2, area.y, &chat.jid, &chat.name);
    let left = area.x + 8;
    let right = area.right().saturating_sub(2);

    let time = chat_time(chat.last_message_at, pen.now);
    let from = right.saturating_sub(width(&time) as u16);
    pen.put(from, area.y, 12, &time, if chat.unread { s.accent } else { s.dim }, PLAIN);
    let room = usize::from(from.saturating_sub(left + 1));
    pen.put(left, area.y, room, &clip(&chat.name, room), s.text, if chat.unread { BOLD } else { PLAIN });

    // from the right: the count, then the little marks
    let mut edge = right;
    if chat.unread {
        let count = chat.unread_count.filter(|n| *n > 0).map_or(" ".into(), |n| if n > 99 { "99+".into() } else { n.to_string() });
        edge = edge.saturating_sub(width(&count) as u16 + 1);
        let ground = if muted(chat, pen.now) { s.dim } else { s.accent };
        let ink = if muted(chat, pen.now) { s.side } else { s.on_accent };
        pen.pill(edge - 1, area.y + 1, &count, ink, ground, BOLD);
        edge -= 2;
    }
    for (on, mark) in [(chat.pinned, "📌"), (muted(chat, pen.now), "🔕")] {
        if on {
            edge = edge.saturating_sub(2);
            pen.put(edge, area.y + 1, 2, mark, s.dim, PLAIN);
            edge = edge.saturating_sub(1);
        }
    }
    let room = usize::from(edge.saturating_sub(left));
    let (words, ink) = if let Some((state, _)) = app.typing.get(&chat.jid) {
        (if *state == ChatPresenceState::Recording { "recording…" } else { "typing…" }.to_owned(), s.good)
    } else if let Some(draft) = &chat.draft {
        (format!("Draft: {}", joney_protocol::one_line(draft, 80)), s.accent)
    } else {
        (preview(chat), if chat.unread { s.text } else { s.dim })
    };
    pen.put(left, area.y + 1, room, &clip(&words, room), ink, PLAIN);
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
