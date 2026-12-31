//! The conversation: bubbles over the wallpaper.
//!
//! Wrapping a message is the only slow part, so each is laid out once for a
//! width and kept until something about it changes. A layout holds no colours,
//! only which one it wants, so a change of theme costs nothing here.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use joney_protocol::{Ack, ChatKind, MediaState, Message, MessageKind};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use super::{BOLD, BUBBLE, PLAIN, Pen, middle};
use crate::app::App;
use crate::app::{Focus, Hit, OpenChat, clock, day, gist};
use crate::motion::QUICK;
use crate::text::{clip, dress, spans, width, wrap};

/// The widest a bubble gets, however wide the window: long lines are hard to read.
const WIDEST: usize = 64;
/// The largest a photo is shown.
const PHOTO: (u32, u32) = (44, 14);

// Which colour a run of words wants. They ride in the style as palette numbers.
const TEXT: Color = Color::Indexed(0);
const DIM: Color = Color::Indexed(1);
const LINK: Color = Color::Indexed(2);
const READ: Color = Color::Indexed(3);
const BAD: Color = Color::Indexed(4);
const WHO: Color = Color::Indexed(5);

enum Line {
    Words(Vec<Span<'static>>),
    /// Part of the message this one answers.
    Quote(String, bool),
    /// One row of the photo.
    Photo,
}

struct Bubble {
    wide: usize,
    lines: Vec<Line>,
    photo: Option<(String, (u16, u16))>,
    /// The time and the ticks.
    foot: Vec<Span<'static>>,
    reactions: Option<String>,
}

impl Bubble {
    fn tall(&self) -> usize {
        // the row under it holds its lower edge and the gap to the next one
        self.lines.len() + 1 + usize::from(self.reactions.is_some())
    }
}

#[derive(Default)]
pub struct Cache {
    room: usize,
    known: HashMap<String, (u64, Rc<Bubble>)>,
}

enum Item<'a> {
    /// Something said by nobody: a day, or what happened in a group.
    Chip(String),
    Said(&'a Message, Rc<Bubble>),
}

impl Item<'_> {
    fn tall(&self) -> usize {
        match self {
            Item::Chip(_) => 2,
            Item::Said(_, b) => b.tall(),
        }
    }
}

pub(super) fn draw(pen: &mut Pen, area: Rect, open: &OpenChat) {
    let (app, s) = (pen.app, pen.s);
    app.words.borrow_mut().clear();
    if area.height == 0 || area.width < 12 {
        return;
    }
    app.page.set(area.height.into());
    if open.messages.is_empty() {
        app.reach.set(0);
        let words = if open.loading { " Getting your messages… " } else { " Nothing here yet. Say hello! " };
        return chip(pen, area, area.y + area.height / 2, words);
    }
    let room = (usize::from(area.width) * 74 / 100).clamp(8, WIDEST).min(usize::from(area.width) - 6);
    let items = items(pen, open, room);
    let total: usize = items.iter().map(Item::tall).sum::<usize>() + 1;
    let page = usize::from(area.height);
    let reach = total.saturating_sub(page);
    app.reach.set(reach);
    settle(app, open, &items, reach, page);

    let glide = app.motion.follow(&format!("scroll:{}", open.jid), open.scroll.get() as f32, QUICK);
    let last = items.last().map_or(0, Item::tall) as f32;
    let landing = if open.scroll.get() == 0 { app.motion.knocked("land") * last } else { 0.0 };
    let scroll = (glide - landing).round() as i32;
    // from the bottom up, and no further than can be seen
    let mut foot = i32::from(area.bottom()) + scroll;
    for item in items.iter().rev() {
        let top = foot - item.tall() as i32;
        if top < i32::from(area.bottom()) && foot > i32::from(area.y) {
            match item {
                Item::Chip(words) if (i32::from(area.y)..i32::from(area.bottom())).contains(&top) => {
                    chip(pen, area, top as u16, words);
                }
                Item::Chip(_) => {}
                Item::Said(m, bubble) => said(pen, area, top, m, bubble),
            }
        }
        foot = top;
        if foot <= i32::from(area.y) {
            break;
        }
    }
    if open.scroll.get() > page / 2 {
        let words = " ↓ Newest ";
        let spot = Rect::new(area.right().saturating_sub(15), area.bottom() - 1, width(words) as u16 + 2, 1);
        pen.pill(spot.x, spot.y, words, s.on_accent, s.accent, BOLD);
        pen.hit(spot, Hit::Newest);
    }
}

/// Keep the page where it was when something new lands below it, and bring a
/// picked message into view.
fn settle(app: &crate::app::App, open: &OpenChat, items: &[Item], reach: usize, page: usize) {
    let mut scroll = open.scroll.get();
    let newest = open.messages.last().map(|m| m.id.clone());
    if *open.tail.borrow() != newest {
        let before = open.tail.replace(newest);
        if scroll > 0 && let Some(before) = before {
            let is_it = |i: &Item| matches!(i, Item::Said(m, _) if m.id == before);
            if items.iter().any(is_it) {
                scroll += items.iter().rev().take_while(|i| !is_it(i)).map(Item::tall).sum::<usize>();
            }
        }
    }
    if app.seek.take() && let Some(picked) = &open.picked {
        let is_it = |i: &Item| matches!(i, Item::Said(m, _) if m.id == *picked);
        if let Some(at) = items.iter().position(is_it) {
            let below: usize = items[at + 1..].iter().map(Item::tall).sum();
            let top = below + items[at].tall();
            scroll = scroll.min(below).max((top + 1).saturating_sub(page));
        }
    }
    open.scroll.set(scroll.min(reach));
}

/// A message reads "not sent" when this run's send failed, or when the store
/// says the send failed - so a failure survives a restart.
fn not_sent(app: &App, m: &Message) -> bool {
    app.failed.contains(&m.id) || m.ack == Ack::Failed
}

fn items<'a>(pen: &Pen, open: &'a OpenChat, room: usize) -> Vec<Item<'a>> {
    let app = pen.app;
    let mut cache = app.bubbles.borrow_mut();
    if cache.room != room {
        cache.known.clear();
        cache.room = room;
    }
    // layouts of chats long since closed
    if cache.known.len() > open.messages.len() * 2 + 400 {
        cache.known.retain(|id, _| open.messages.iter().any(|m| m.id == *id));
    }
    // what the find line is looking for, when it is showing what it found: the
    // term is drawn in the theme's accent inside the words that carry it
    let accent: Color = pen.s.accent.into();
    let find = app
        .find
        .as_ref()
        .filter(|find| find.asked && !find.hits.is_empty())
        .map(|find| find.query.text.trim().to_owned());
    let find = find.as_deref();
    let mut out = Vec::with_capacity(open.messages.len() + 8);
    let mut today = String::new();
    let mut speaker: Option<&str> = None;
    for m in &open.messages {
        if !shown(app.find.as_ref(), &m.id) {
            continue;
        }
        let on = day(m.ts, pen.now);
        if on != today {
            out.push(Item::Chip(format!(" {on} ")));
            today = on;
            speaker = None;
        }
        if open.fresh.as_ref() == Some(&m.id) {
            out.push(Item::Chip(" New messages ".into()));
            speaker = None;
        }
        if matches!(m.kind, MessageKind::System | MessageKind::Call) {
            out.push(Item::Chip(format!(" {} ", clip(&gist(m), room))));
            speaker = None;
            continue;
        }
        let named = open.kind == ChatKind::Group && !m.from_me && speaker != Some(m.sender_jid.as_str());
        speaker = Some(if m.from_me { "" } else { &m.sender_jid });
        let failed = not_sent(app, m);
        let hit = find.map(|term| (accent, term));
        let stamp = stamp(m, named, failed, find);
        let bubble = match cache.known.get(&m.id) {
            Some((known, bubble)) if *known == stamp => bubble.clone(),
            _ => {
                let answered = m.reply_to.as_ref().and_then(|id| open.messages.iter().find(|o| o.id == *id));
                let who = answered.map(|a| if a.from_me { "You".into() } else { name_of(a, open) });
                let bubble = Rc::new(lay(m, room, named, failed, who, hit));
                cache.known.insert(m.id.clone(), (stamp, bubble.clone()));
                bubble
            }
        };
        out.push(Item::Said(m, bubble));
    }
    out
}

/// Whether the thread shows this message: everything, unless the find line is
/// showing what it found. Esc puts the line away and the whole thread is back.
fn shown(find: Option<&crate::app::Find>, id: &str) -> bool {
    match find {
        Some(find) if find.asked && !find.hits.is_empty() => {
            find.hits.iter().any(|hit| hit == id)
        }
        _ => true,
    }
}

/// The term the find line is on, drawn in the accent colour inside the words.
/// Case is ignored and every occurrence on a line is marked, because a line that
/// says it twice should say which twice.
fn highlight(spans: Vec<Span<'static>>, hit: Option<(Color, &str)>) -> Vec<Span<'static>> {
    let Some((accent, term)) = hit else { return spans };
    if term.is_empty() {
        return spans;
    }
    // ascii lowercase keeps every byte where it was, so the split indexes stay
    // right; a term with a case-folding non-ascii letter is left unmarked rather
    // than marked in the wrong place
    let needle = term.to_ascii_lowercase();
    let mut out = Vec::with_capacity(spans.len() + 2);
    for span in spans {
        let text = span.content.to_string();
        let lower = text.to_ascii_lowercase();
        if !lower.contains(&needle) {
            out.push(span);
            continue;
        }
        let mut at = 0usize;
        while let Some(found) = lower[at..].find(&needle) {
            let start = at + found;
            let end = start + needle.len();
            if start > at {
                out.push(Span::styled(text[at..start].to_string(), span.style));
            }
            out.push(Span::styled(
                text[start..end].to_string(),
                span.style.fg(accent).add_modifier(Modifier::BOLD),
            ));
            at = end;
        }
        if at < text.len() {
            out.push(Span::styled(text[at..].to_string(), span.style));
        }
    }
    out
}

fn name_of(m: &Message, open: &OpenChat) -> String {
    if m.sender_name.is_empty() { open.name.clone() } else { m.sender_name.clone() }
}

/// Everything about a message that changes how it is laid out.
fn stamp(m: &Message, named: bool, failed: bool, find: Option<&str>) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    (named, failed, m.kind as u8, &m.text, m.edited_at, m.starred, m.ack as u8, &m.reply_preview).hash(&mut h);
    // what the find line is looking for changes how the words are drawn, so
    // a bubble laid out for one search must not be reused for another
    find.hash(&mut h);
    if let Some(media) = &m.media {
        (media.state as u8, &media.local_path).hash(&mut h);
    }
    m.reactions.iter().for_each(|r| r.emoji.hash(&mut h));
    m.poll.iter().flat_map(|p| &p.options).for_each(|o| o.votes.hash(&mut h));
    h.finish()
}

fn lay(
    m: &Message,
    room: usize,
    named: bool,
    failed: bool,
    answered: Option<String>,
    hit: Option<(Color, &str)>,
) -> Bubble {
    let plain = Style::new().fg(TEXT);
    let dim = Style::new().fg(DIM);
    let link = Style::new().fg(LINK).add_modifier(Modifier::UNDERLINED);
    let mut lines: Vec<Line> = Vec::new();
    let mut photo = None;
    let one = |words: String, style: Style| Line::Words(vec![Span::styled(clip(&words, room), style)]);
    if named {
        let name = if m.sender_name.is_empty() { format!("+{}", ChatKind::phone_of(&m.sender_jid)) } else { m.sender_name.clone() };
        lines.push(one(name, Style::new().fg(WHO).add_modifier(BOLD)));
    }
    if m.forwarded > 0 {
        lines.push(one("Forwarded".into(), dim.add_modifier(Modifier::ITALIC)));
    }
    if let Some(quoted) = &m.reply_preview {
        lines.extend(answered.map(|who| Line::Quote(clip(&who, room - 2), true)));
        lines.push(Line::Quote(clip(&joney_protocol::one_line(quoted, 200), room - 2), false));
    }
    if let Some(media) = &m.media {
        let shows = matches!(m.kind, MessageKind::Image | MessageKind::Sticker) && media.state == MediaState::Ready;
        match media.local_path.as_ref().filter(|_| shows) {
            Some(path) => {
                let size = fit(media.width.unwrap_or(4), media.height.unwrap_or(3), room as u32);
                lines.extend((0..size.1).map(|_| Line::Photo));
                photo = Some((path.clone(), size));
            }
            None => {
                let what = match m.kind {
                    MessageKind::Image => "📷 Photo".into(),
                    MessageKind::Video => "🎥 Video".into(),
                    MessageKind::Gif => "🎥 GIF".into(),
                    MessageKind::Sticker => "✨ Sticker".into(),
                    MessageKind::Audio => "🎵 Audio".into(),
                    MessageKind::Voice => format!("🎤 {}", gist(m)),
                    _ => format!("📄 {}", media.filename.as_deref().unwrap_or("Document")),
                };
                lines.push(one(what, plain.add_modifier(BOLD)));
                let state = match media.state {
                    MediaState::Remote => "click to get it",
                    MediaState::Downloading => "getting it…",
                    MediaState::Ready => "click to open it",
                    MediaState::Failed => "it didn't arrive, click to try again",
                    MediaState::Expired => "WhatsApp doesn't have it any more",
                };
                let about = if media.bytes > 0 { format!("{}, {state}", size(media.bytes)) } else { state.into() };
                lines.push(one(about, dim));
            }
        }
    }
    if let Some(place) = &m.location {
        let name = place.name.clone().unwrap_or_else(|| if place.live { "Live location".into() } else { "Location".into() });
        lines.push(one(format!("📍 {name}"), plain.add_modifier(BOLD)));
        lines.extend(place.address.clone().map(|a| one(a, dim)));
        lines.push(one(format!("https://maps.google.com/?q={:.5},{:.5}", place.latitude, place.longitude), link));
    }
    for card in m.contacts.iter().flatten() {
        lines.push(one(format!("👤 {}", card.name), plain.add_modifier(BOLD)));
        lines.extend(card.phone.clone().map(|p| one(p, dim)));
    }
    if let Some(poll) = &m.poll {
        let question = dress(&poll.question, plain.add_modifier(BOLD), link);
        lines.extend(wrap(&question, room).iter().map(|l| Line::Words(spans(l))));
        let most = poll.options.iter().map(|o| o.votes).max().unwrap_or(0).max(1);
        for option in &poll.options {
            let mine = poll.my_votes.contains(&option.name);
            let votes = option.votes.to_string();
            let name = clip(&option.name, room.saturating_sub(votes.len() + 3));
            let gap = room.min(30).saturating_sub(width(&name) + votes.len() + 2).max(1);
            lines.push(Line::Words(vec![
                Span::styled(if mine { "● " } else { "○ " }, Style::new().fg(LINK)),
                Span::styled(name, plain),
                Span::styled(format!("{}{votes}", " ".repeat(gap)), dim),
            ]));
            let filled = room.min(30) * option.votes as usize / most as usize;
            lines.push(Line::Words(vec![
                Span::styled("━".repeat(filled), Style::new().fg(LINK)),
                Span::styled("─".repeat(room.min(30) - filled), dim),
            ]));
        }
    }
    let words = match m.kind {
        MessageKind::Revoked => Some(gist(m)),
        // a file's name has been said already
        MessageKind::Document if m.text == m.media.as_ref().and_then(|x| x.filename.clone()) => None,
        _ if m.poll.is_some() => None,
        _ => m.text.clone().filter(|t| !t.trim().is_empty()),
    };
    if let Some(words) = words {
        let style = if m.kind == MessageKind::Revoked { dim.add_modifier(Modifier::ITALIC) } else { plain };
        lines.extend(
            wrap(&dress(words.trim_end(), style, link), room)
                .iter()
                .map(|l| Line::Words(highlight(spans(l), hit))),
        );
    }

    let mut foot = Vec::new();
    if failed {
        foot.push(Span::styled("not sent", Style::new().fg(BAD).add_modifier(BOLD)));
    } else {
        let mut words = String::new();
        if m.starred {
            words += "★ ";
        }
        if m.edited_at.is_some() {
            words += "edited ";
        }
        foot.push(Span::styled(words + &clock(m.ts), dim));
        if m.from_me && m.kind != MessageKind::Revoked {
            let (tick, ink) = match m.ack {
                Ack::Pending => (" …", DIM),
                Ack::Sent => (" ✓", DIM),
                Ack::Delivered => (" ✓✓", DIM),
                Ack::Read | Ack::Played => (" ✓✓", READ),
                Ack::Failed => (" !", DIM),
            };
            foot.push(Span::styled(tick, Style::new().fg(ink)));
        }
    }
    let footing = foot.iter().map(|f| width(&f.content)).sum::<usize>();
    // the time shares the last line of words when there is room beside them
    let beside = match lines.last() {
        Some(Line::Words(last)) => {
            let last = last.iter().map(|f| width(&f.content)).sum::<usize>();
            (last + 2 + footing <= room).then_some(last + 2 + footing)
        }
        _ => None,
    };
    if beside.is_none() {
        lines.push(Line::Words(Vec::new()));
    }
    let widest = lines.iter().map(|l| match l {
        Line::Words(words) => words.iter().map(|f| width(&f.content)).sum(),
        Line::Quote(words, _) => width(words) + 2,
        Line::Photo => photo.as_ref().map_or(0, |p| p.1.0.into()),
    });
    let wide = widest.max().unwrap_or(0).max(beside.unwrap_or(footing)).min(room);
    Bubble { wide, lines, photo, foot, reactions: reactions(m) }
}

/// Each emoji once, the first used first, and how many people in all.
fn reactions(m: &Message) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    for r in m.reactions.iter().filter(|r| !r.emoji.is_empty()) {
        if !seen.contains(&r.emoji.as_str()) {
            seen.push(&r.emoji);
        }
    }
    let all = m.reactions.iter().filter(|r| !r.emoji.is_empty()).count();
    seen.truncate(4);
    match all {
        0 => None,
        1 => Some(seen.concat()),
        _ => Some(format!("{} {all}", seen.concat())),
    }
}

/// The columns and rows a photo gets, keeping its shape. A row is two pixels.
fn fit(wide: u32, tall: u32, room: u32) -> (u16, u16) {
    let (wide, tall) = (wide.max(1) as f32, tall.max(1) as f32);
    let scale = (PHOTO.0.min(room) as f32 / wide).min(PHOTO.1 as f32 * 2.0 / tall);
    (((wide * scale) as u16).max(2), ((tall * scale / 2.0) as u16).max(1))
}

fn size(bytes: u64) -> String {
    match bytes {
        0..=999_999 => format!("{} KB", (bytes / 1000).max(1)),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

fn chip(pen: &mut Pen, area: Rect, y: u16, words: &str) {
    let s = pen.s;
    let x = area.x + area.width.saturating_sub(width(words) as u16 + 2) / 2;
    let spot = pen.pane(Rect::new(x, y, width(words) as u16 + 2, 1), s.panel, BUBBLE);
    pen.put(spot.x, y, spot.width.into(), words, s.dim, PLAIN);
}

fn said(pen: &mut Pen, area: Rect, top: i32, m: &Message, bubble: &Bubble) {
    let (app, s) = (pen.app, pen.s);
    let open = app.open.as_ref();
    let wide = bubble.wide as u16 + 2;
    let x = if m.from_me { area.right() - wide - 2 } else { area.x + 2 };
    let shown = |row: usize| {
        let y = top + row as i32;
        (y >= i32::from(area.y) && y < i32::from(area.bottom())).then_some(y as u16)
    };
    let first = top.max(area.y.into()) as u16;
    let end = (top + bubble.lines.len() as i32).clamp(area.y.into(), area.bottom().into()) as u16;
    let spot = Rect::new(x, first, wide, end.saturating_sub(first));
    app.words.borrow_mut().push(spot);
    let picked = app.focus == Focus::Talk && open.is_some_and(|o| o.picked.as_ref() == Some(&m.id));
    let mut ground = if m.from_me { s.mine } else { s.theirs };
    if picked || pen.over(spot) {
        ground = ground.to(s.text, 0.07);
    }
    let edge = if picked { (s.accent, 1.0) } else { (ground, BUBBLE) };
    let ink = |c: Option<Color>| match c {
        Some(DIM) => s.dim.readable_on(&[ground], 4.5),
        Some(LINK) => s.accent.readable_on(&[ground], 4.5),
        Some(READ) => s.read.readable_on(&[ground], 4.5),
        Some(BAD) => s.bad.readable_on(&[ground], 4.5),
        Some(WHO) => s.person_ink(&m.sender_jid).readable_on(&[ground], 4.5),
        _ => s.text,
    };
    let inner = x + 1;
    for (i, line) in bubble.lines.iter().enumerate() {
        let Some(y) = shown(i) else { continue };
        pen.edge(x, y, "▐", edge, None);
        pen.edge(x + wide - 1, y, "▌", edge, None);
        let tint = if matches!(line, Line::Quote(..)) { ground.to(s.accent, 0.14) } else { ground };
        pen.glass(Rect::new(inner, y, wide - 2, 1), tint, BUBBLE);
        match line {
            Line::Words(words) => {
                let mut at = inner;
                for span in words {
                    let style = span.style.fg(ink(span.style.fg).into());
                    at = pen.styled(at, y, bubble.wide, &span.content, style);
                }
            }
            Line::Quote(words, who) => {
                pen.mark(inner, y, "▌", s.accent);
                let (ink, how) = if *who { (ink(Some(LINK)), BOLD) } else { (ink(Some(DIM)), PLAIN) };
                pen.put(inner + 2, y, bubble.wide - 2, words, ink, how);
            }
            Line::Photo => {}
        }
        if i + 1 == bubble.lines.len() {
            let footing = bubble.foot.iter().map(|f| width(&f.content)).sum::<usize>() as u16;
            let mut at = inner + wide - 2 - footing;
            for span in &bubble.foot {
                at = pen.styled(at, y, footing.into(), &span.content, span.style.fg(ink(span.style.fg).into()));
            }
        }
    }
    if let Some((path, size)) = &bubble.photo {
        let from = bubble.lines.iter().position(|l| matches!(l, Line::Photo)).unwrap_or(0);
        let picture = app.pictures.borrow_mut().get(path, *size);
        for row in 0..size.1 {
            let Some(y) = shown(from + usize::from(row)) else { continue };
            for column in 0..size.0 {
                let (over, under) = match &picture {
                    Some(p) if column < p.columns && row < p.rows => p.cell(column, row),
                    Some(_) => (ground, ground),
                    None => (ground.to(s.paper, 0.4), ground.to(s.paper, 0.4)),
                };
                let cell = &mut pen.buf[(inner + column, y)];
                cell.set_symbol("▀").set_fg(over.into()).set_bg(under.into());
            }
            if picture.is_none() && row == size.1 / 2 {
                middle(pen, Rect::new(inner, y, size.0, 1), y, "loading…", s.dim, PLAIN);
            }
        }
    }
    if let Some(y) = shown(bubble.lines.len()) {
        pen.edge(x, y, "▝", edge, None);
        (1..wide - 1).for_each(|i| pen.edge(x + i, y, "▀", edge, None));
        pen.edge(x + wide - 1, y, "▘", edge, None);
        if let Some(words) = &bubble.reactions {
            let flash = app.motion.knocked(&format!("react:{}", m.id));
            let from = if m.from_me { (x + wide).saturating_sub(width(words) as u16 + 3) } else { x + 1 };
            pen.pill(from, y, words, s.text, s.panel.to(s.accent, flash), PLAIN);
        }
    }
    pen.hit(spot, Hit::Message(m.id.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_term_the_find_line_is_on_is_drawn_in_the_accent() {
        let line = vec![Span::styled(String::from("the invoice is late"), Style::new())];
        let out = highlight(line, Some((Color::Indexed(2), "invoice")));
        assert_eq!(out.len(), 3, "the words are split round the term");
        assert_eq!(out[1].content, "invoice");
        assert_eq!(out[1].style.fg, Some(Color::Indexed(2)));
        let upper = vec![Span::styled(String::from("INVOICE"), Style::new())];
        let out = highlight(upper, Some((Color::Indexed(2), "invoice")));
        assert_eq!(out.len(), 1, "case does not stop the mark");
        assert_eq!(out[0].style.fg, Some(Color::Indexed(2)));
        let twice = vec![Span::styled(String::from("invoice, invoice"), Style::new())];
        let out = highlight(twice, Some((Color::Indexed(2), "invoice")));
        assert_eq!(out.len(), 5, "both are marked, with the words between them");
        assert!(highlight(vec![Span::styled(String::from("nothing"), Style::new())], None).len() == 1);
    }

    #[test]
    fn the_thread_shows_only_the_matches_while_the_find_line_is_showing_them() {
        let mut find = crate::app::Find::default();
        assert!(shown(Some(&find), "m1"), "before a search the thread is whole");
        find.asked = true;
        assert!(
            shown(Some(&find), "m1"),
            "a search with nothing in it does not hide the thread"
        );
        find.hits = vec![String::from("m2")];
        assert!(!shown(Some(&find), "m1"), "a message that was not found is hidden");
        assert!(shown(Some(&find), "m2"), "and one that was is not");
        assert!(shown(None, "m1"), "with the find line away everything is back");
    }

    fn text(words: &str) -> Message {
        let mut m = Message::new("a", "c@s.whatsapp.net", 1_700_000_000_000);
        m.text = Some(words.into());
        m
    }

    #[test]
    fn the_time_shares_the_last_line_when_there_is_room() {
        assert_eq!(lay(&text("ok"), 40, false, false, None, None).lines.len(), 1);
        assert_eq!(lay(&text(&"x".repeat(38)), 40, false, false, None, None).lines.len(), 2);
    }

    #[test]
    fn nothing_in_a_bubble_is_wider_than_it() {
        let mut m = text("some words, and a_very_long_thing_with_no_spaces_in_it_at_all");
        m.reply_preview = Some("what was said before, which went on for quite a while".into());
        m.sender_name = "Somebody With A Long Name".into();
        for room in [8, 13, 24, 64] {
            let b = lay(&m, room, true, false, Some("Somebody Else Entirely".into()), None);
            assert!(b.wide <= room);
            for line in &b.lines {
                let wide = match line {
                    Line::Words(w) => w.iter().map(|f| width(&f.content)).sum(),
                    Line::Quote(w, _) => width(w) + 2,
                    Line::Photo => 0,
                };
                assert!(wide <= b.wide, "{wide} in {}", b.wide);
            }
        }
    }

    #[test]
    #[test]
    fn a_failure_from_the_store_still_reads_not_sent() {
        let mut app = crate::app::App::default();
        let mut m = text("did it go");
        m.from_me = true;
        m.ack = Ack::Failed;
        assert!(not_sent(&app, &m), "a stored failure shows with an empty session list");
        app.failed.insert(m.id.clone());
        m.ack = Ack::Sent;
        assert!(not_sent(&app, &m), "and a failure from this run still shows");
        m.ack = Ack::Read;
        app.failed.clear();
        assert!(!not_sent(&app, &m), "a delivered message does not");
    }
    fn reactions_are_counted_once_each() {
        let mut m = text("x");
        for emoji in ["👍", "👍", "🔥"] {
            m.reactions.push(joney_protocol::Reaction { emoji: emoji.into(), sender_jid: "a".into(), sender_name: "a".into(), ts: 0 });
        }
        assert_eq!(reactions(&m).unwrap(), "👍🔥 3");
    }

    #[test]
    fn g_goes_to_the_message_that_was_answered() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = crate::app::App::default();
        let mut open = crate::app::OpenChat::default();
        open.jid = String::from("c@s.whatsapp.net");
        let mut first = Message::new("m1", "c@s.whatsapp.net", 1_000);
        first.text = Some("the first word".into());
        let mut second = Message::new("m2", "c@s.whatsapp.net", 2_000);
        second.text = Some("answering it".into());
        second.reply_to = Some(String::from("m1"));
        open.messages = vec![first, second];
        open.picked = Some(String::from("m2"));
        app.open = Some(open);
        app.focus = crate::app::Focus::Talk;
        app.key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        assert_eq!(
            app.open.as_ref().unwrap().picked.as_deref(),
            Some("m1"),
            "g goes to the message that was answered"
        );
    }

    #[test]
    fn a_jump_to_a_message_that_is_not_here_asks_for_older_pages() {
        let mut app = crate::app::App::default();
        let mut open = crate::app::OpenChat::default();
        open.jid = String::from("c@s.whatsapp.net");
        let mut only = Message::new("m9", "c@s.whatsapp.net", 1_000);
        only.text = Some("here".into());
        open.messages = vec![only];
        open.has_more = true;
        app.open = Some(open);
        app.jump_to("far-above");
        assert_eq!(app.pending_jump.as_deref(), Some("far-above"), "the jump waits for its page");
        assert!(
            app.out.iter().any(|c| matches!(c, joney_protocol::Command::LoadMessages { .. })),
            "and older pages are asked for: {:?}",
            app.out
        );
    }

    #[test]
    fn a_jump_to_a_message_that_is_here_picks_it() {
        let mut app = crate::app::App::default();
        let mut open = crate::app::OpenChat::default();
        open.jid = String::from("c@s.whatsapp.net");
        let mut first = Message::new("m1", "c@s.whatsapp.net", 1_000);
        first.text = Some("the first".into());
        let mut second = Message::new("m2", "c@s.whatsapp.net", 2_000);
        second.text = Some("the second".into());
        open.messages = vec![first, second];
        app.open = Some(open);
        app.jump_to("m1");
        assert_eq!(app.open.as_ref().unwrap().picked.as_deref(), Some("m1"));
        assert!(app.pending_jump.is_none(), "a jump that landed straight away is not remembered");
    }

    #[test]
    fn a_waiting_jump_lands_when_the_page_arrives() {
        let mut app = crate::app::App::default();
        let mut open = crate::app::OpenChat::default();
        open.jid = String::from("c@s.whatsapp.net");
        let mut here = Message::new("m9", "c@s.whatsapp.net", 3_000);
        here.text = Some("here".into());
        open.messages = vec![here];
        app.open = Some(open);
        app.pending_jump = Some(String::from("m1"));
        let mut above = Message::new("m1", "c@s.whatsapp.net", 1_000);
        above.text = Some("the one above".into());
        app.on_page(joney_protocol::MessagePage { messages: vec![above], has_more: false, from_store: true });
        assert_eq!(
            app.open.as_ref().unwrap().picked.as_deref(),
            Some("m1"),
            "the jump lands on the page it was waiting for"
        );
        assert!(app.pending_jump.is_none(), "and the wait is spent");
    }

    #[test]
    fn g_on_a_message_that_answers_nothing_says_so() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = crate::app::App::default();
        let mut open = crate::app::OpenChat::default();
        open.jid = String::from("c@s.whatsapp.net");
        let mut plain = Message::new("m1", "c@s.whatsapp.net", 1_000);
        plain.text = Some("nothing quoted".into());
        open.messages = vec![plain];
        open.picked = Some(String::from("m1"));
        app.open = Some(open);
        app.focus = crate::app::Focus::Talk;
        app.key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        let said = app.toast.as_ref().map(|(words, _, _)| words.clone()).unwrap_or_default();
        assert!(said.contains("answers nothing"), "it says why: {said:?}");
        assert_eq!(app.open.as_ref().unwrap().picked.as_deref(), Some("m1"), "and the pick does not move");
    }

    #[test]
    fn the_menu_offers_the_message_it_answers_only_when_there_is_one() {
        let mut answering = Message::new("m2", "c@s.whatsapp.net", 2_000);
        answering.text = Some("answering it".into());
        answering.reply_to = Some(String::from("m1"));
        let menu = crate::popup::Popup::message_menu(&answering, false);
        let labels: Vec<String> = menu.rows.iter().map(|r| r.label.clone()).collect();
        assert!(
            labels.iter().any(|l| l.contains("Go to the message it answers")),
            "the row is there when there is something to go to: {labels:?}"
        );
        let mut plain = Message::new("m3", "c@s.whatsapp.net", 3_000);
        plain.text = Some("nothing quoted".into());
        let menu = crate::popup::Popup::message_menu(&plain, false);
        let labels: Vec<String> = menu.rows.iter().map(|r| r.label.clone()).collect();
        assert!(
            !labels.iter().any(|l| l.contains("Go to the message it answers")),
            "and absent when there is not: {labels:?}"
        );
    }

    #[test]
    fn choosing_go_to_the_message_it_answers_jumps_to_it() {
        let mut app = crate::app::App::default();
        let mut open = crate::app::OpenChat::default();
        open.jid = String::from("c@s.whatsapp.net");
        let mut first = Message::new("m1", "c@s.whatsapp.net", 1_000);
        first.text = Some("the first".into());
        let mut second = Message::new("m2", "c@s.whatsapp.net", 2_000);
        second.text = Some("answering it".into());
        second.reply_to = Some(String::from("m1"));
        open.messages = vec![first, second];
        open.picked = Some(String::from("m2"));
        app.open = Some(open);
        app.popup = Some(crate::popup::Popup::message_menu(&app.open.as_ref().unwrap().messages[1], false));
        app.act(crate::popup::Act::JumpTo(String::from("m1")));
        assert!(app.popup.is_none(), "the menu closes");
        assert_eq!(
            app.open.as_ref().unwrap().picked.as_deref(),
            Some("m1"),
            "and the pick is on the message it answers"
        );
    }

    #[test]
    fn a_photo_keeps_its_shape_and_fits() {
        assert_eq!(fit(1600, 900, 64), (44, 12));
        assert_eq!(fit(900, 1600, 64), (15, 14));
        assert_eq!(fit(1600, 900, 20).0, 20);
    }
}
