//! The conversation: the header, what was said, who is typing, and what joney has to say.
//!
//! What was said is on glass over the look's scene, yours on the right and everybody else's
//! on the left with their tile beside it. The lines across it, the title, the dots and the
//! notices are janem's.
//!
//! Wrapping a message is the only slow part, so each is laid out once for a width and kept
//! until something about it changes. A layout holds no colours, only which one it wants, so
//! a change of look costs nothing here.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use joney_protocol::{Ack, BridgeConnState, ChatKind, ChatPresenceState, MediaState, Message, MessageKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use super::glass::{Pane, Shape, THICK};
use super::{Column, Key, button, cell_width, centre, fit as cut, hit, over, person, tile};
use crate::app::{App, Focus, Hit, NOTICE, OpenChat, Tone, clock, day, gist};
use crate::paint;
use crate::popup::Act;
use crate::text::{clip, dress, spans, width, wrap};
use crate::theme::{Theme, Token};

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

const BOLD: Modifier = Modifier::BOLD;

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
    reactions: Vec<(String, usize)>,
}

impl Bubble {
    fn tall(&self) -> usize {
        // the row under it holds its lower edge and the gap to the next one
        self.lines.len() + 1 + usize::from(!self.reactions.is_empty())
    }
}

#[derive(Default)]
pub struct Cache {
    room: usize,
    known: HashMap<String, (u64, Rc<Bubble>)>,
}

enum Item<'a> {
    /// Something said by nobody: a day, where the new messages start, or what happened.
    Chip(String, Token),
    /// A message, and whether it is the first of somebody's in a row.
    Said(&'a Message, Rc<Bubble>, bool),
}

impl Item<'_> {
    fn tall(&self) -> usize {
        match self {
            Item::Chip(..) => 2,
            Item::Said(_, b, _) => b.tall(),
        }
    }
}

/// what your bubbles and everybody else's are made of
pub(crate) fn tints(theme: &Theme) -> [Color; 2] {
    let strong = theme.color(Token::TextStrong);
    let mine = theme.wash(theme.color(Token::Accent), strong, 0.27);
    let light = theme.look().recipe().light;
    // on nearly white paper a paler bubble is no bubble, so there it is a shade darker
    let theirs = theme.wash(theme.color(Token::BorderFocus), strong, if light { 0.13 } else { 0.3 });
    [mine, theirs]
}

/// what was said
pub(super) fn messages(buf: &mut Buffer, app: &App, open: &OpenChat, area: Rect, column: Column) {
    let theme = &app.theme;
    if area.height == 0 || area.width < 12 {
        return;
    }
    let mut inner = area;
    // while the connection is down the list below is only what joney had. the line takes its
    // row out of the list rather than covering the top message
    if let Some((said, token)) = stale(app)
        && inner.height > 1
    {
        paint::write(buf, inner.x + column.text, inner.y, inner.right(), &[Span::styled(said, theme.style(token))]);
        inner = Rect { y: inner.y + 1, height: inner.height - 1, ..inner };
    }
    app.page.set(inner.height.into());
    if open.messages.is_empty() {
        app.reach.set(0);
        return nothing_said(buf, app, open, inner, column);
    }
    let hang = if column.hang > 0 { column.hang } else { 0 };
    let room = usize::from((column.measure - hang) * 78 / 100).clamp(8, WIDEST).min(usize::from(area.width - hang) - 6);
    let items = items(app, open, room);
    let total: usize = items.iter().map(Item::tall).sum::<usize>();
    let page = usize::from(inner.height);
    let reach = total.saturating_sub(page);
    app.reach.set(reach);
    settle(app, open, &items, reach, page);

    let glide = app.motion.to(&format!("scroll:{}", open.jid), open.scroll.get() as f32, 180.0);
    let last = items.last().map_or(0, Item::tall) as f32;
    let landing = if open.scroll.get() == 0 { (1.0 - app.motion.fired("land")) * last } else { 0.0 };
    let scroll = (glide - landing).round() as i32;
    // a conversation shorter than the pane starts on its first row, and a longer one is drawn
    // from the bottom up, no further than can be seen
    let mut foot = if total < page { i32::from(inner.y) + total as i32 } else { i32::from(inner.bottom()) + scroll };
    let mut below = 0;
    for item in items.iter().rev() {
        let top = foot - item.tall() as i32;
        if top >= i32::from(inner.bottom()) && matches!(item, Item::Said(..)) {
            below += 1;
        }
        if top < i32::from(inner.bottom()) && foot > i32::from(inner.y) {
            let line = (top >= i32::from(inner.y)).then(|| Rect { y: top.max(0) as u16, height: 1, ..inner });
            match item {
                Item::Chip(words, token) => {
                    if let Some(line) = line {
                        chip(buf, app, line, words, *token);
                    }
                }
                Item::Said(m, bubble, first) => said(buf, app, inner, column, top, m, bubble, *first),
            }
        }
        foot = top;
        if foot <= i32::from(inner.y) {
            break;
        }
    }
    if below > 0 && open.scroll.get() > 2 {
        newer(buf, app, inner, below);
    }
    // a chat fades up when it is opened, so the change of subject is seen. it starts half
    // there, since walking down the chats should not blink
    let page = app.motion.enter(&format!("page:{}", open.jid), 180.0);
    paint::veil(buf, area, theme.paper(), (1.0 - page) * 0.5);
}

/// the way back to the newest message, over the last row
fn newer(buf: &mut Buffer, app: &App, area: Rect, below: usize) {
    let words = format!(" \u{2193} {below} newer ");
    let x = area.right().saturating_sub(cell_width(&words) as u16 + 4);
    let line = Rect { x, y: area.bottom() - 1, width: area.right() - x, height: 1 };
    paint::fill(buf, line, Color::Reset);
    button(buf, app, (x, line.y), &words, Key::Lit, Hit::Newest);
}

/// what the pane says while the connection is down, if anything
fn stale(app: &App) -> Option<(&'static str, Token)> {
    match app.link {
        BridgeConnState::Offline => Some(("offline - nothing new will arrive", Token::Danger)),
        BridgeConnState::Reconnecting if app.loaded => Some(("connecting - the messages may be behind", Token::Warn)),
        BridgeConnState::LoggedOut => Some(("your phone is not linked any more - the menu can link it again", Token::Danger)),
        _ => None,
    }
}

/// something said by nobody, on a little glass of its own in the middle
fn chip(buf: &mut Buffer, app: &App, line: Rect, words: &str, token: Token) {
    let theme = &app.theme;
    let words = format!(" {} ", cut(words, usize::from(line.width).saturating_sub(6)));
    let wide = cell_width(&words) as u16;
    let x = line.x + (line.width - wide.min(line.width)) / 2;
    let news = token == Token::Accent;
    let [mine, theirs] = tints(theme);
    let style = if news { theme.bold(token) } else { theme.style(token) };
    paint::write(buf, x, line.y, line.right(), &[Span::styled(words, style)]);
    app.panes.borrow_mut().push(Pane { x, y: line.y, wide, tint: if news { mine } else { theirs }, thick: 0.75, shape: Shape::Row });
}

/// a chat with nothing in it
fn nothing_said(buf: &mut Buffer, app: &App, open: &OpenChat, area: Rect, column: Column) {
    let theme = &app.theme;
    let middle = area.y + area.height / 2;
    if open.loading {
        // before the first page arrives there is nothing to be empty yet, so the shape of a
        // conversation is there without the words in it
        for (row, wide) in [0.1f32, 0.62, 0.38, 0.0, 0.08, 0.5, 0.7].iter().enumerate() {
            let y = middle.saturating_sub(3) + row as u16;
            if y >= area.bottom() {
                break;
            }
            let light = 0.35 + 0.45 * app.motion.breath(1600.0, row as f32 * 0.07);
            let tone = paint::mix(theme.color(Token::Border), theme.color(Token::BorderFocus), light);
            let words = "\u{2584}".repeat((column.measure as f32 * wide) as usize);
            paint::write(buf, area.x + column.text, y, area.right(), &[Span::styled(words, Style::default().fg(tone))]);
        }
        return;
    }
    centre(buf, area, middle, &[Span::styled("Nothing here yet. Say hello!", theme.style(Token::Muted))]);
}

/// the bar over the conversation: whose it is with their picture, what they are up to under
/// that, and the two things there are to do with it
pub(super) fn header(buf: &mut Buffer, app: &App, open: &OpenChat, area: Rect) {
    let theme = &app.theme;
    super::bar(app, area, tints(theme)[1], 0.7);
    let y = area.bottom().saturating_sub(2);
    let mut x = area.x + 2;
    if super::grid::single(app.regions.get().window.width) {
        x = button(buf, app, (area.x + 1, y), "\u{2039}", Key::Plain, Hit::Search) + 1;
    }
    let what = Hit::Do(Act::ChatMenu(open.jid.clone()));
    let menu = area.right().saturating_sub(9);
    let find = menu.saturating_sub(11);
    let wide = area.width > 44;
    let end = (if wide { find } else { menu }).saturating_sub(1);
    hit(app, Rect::new(x, y, end.saturating_sub(x), 2), what.clone());
    super::picture(buf, app, (x, y), &open.jid, &open.name);
    x += 6;
    if wide {
        button(buf, app, (find, y), " Search ", Key::Plain, Hit::Do(Act::Find));
    }
    button(buf, app, (menu, y), " Menu ", Key::Plain, what);
    let name = cut(&open.name, end.saturating_sub(x).into());
    paint::write(buf, x, y, end, &[Span::styled(name, theme.bold(Token::TextStrong))]);
    let (words, token) = about(app, open);
    paint::write(buf, x, y + 1, area.right() - 2, &[Span::styled(cut(&words, (area.right() - 2).saturating_sub(x).into()), theme.style(token))]);
}

/// what the other side is up to
fn about(app: &App, open: &OpenChat) -> (String, Token) {
    if let Some((state, _)) = app.typing.get(&open.jid) {
        let said = if *state == ChatPresenceState::Recording { "recording a voice message\u{2026}" } else { "typing\u{2026}" };
        return (said.into(), Token::Ok);
    }
    match open.kind {
        ChatKind::Group => match app.members.get(&open.jid) {
            Some(group) if group.people.is_empty() => (format!("{} people", group.count), Token::Muted),
            Some(group) => {
                let names: Vec<&str> = group.people.iter().map(|person| person.name.as_str()).collect();
                (names.join(", "), Token::Muted)
            }
            None => ("Group".into(), Token::Muted),
        },
        ChatKind::Channel => ("Channel".into(), Token::Muted),
        _ => match app.online.get(&open.jid) {
            Some((true, _)) => ("online".into(), Token::Ok),
            Some((false, Some(seen))) => {
                let on = day(*seen, chrono::Utc::now().timestamp_millis()).to_lowercase();
                (format!("last seen {on} at {}", clock(*seen)), Token::Muted)
            }
            _ => {
                let number = ChatKind::phone_of(&open.jid);
                (if number.is_empty() { String::new() } else { format!("+{number}") }, Token::Muted)
            }
        },
    }
}

/// who is typing, with three dots that take turns
pub(super) fn typing(buf: &mut Buffer, app: &App, open: &OpenChat, area: Rect, column: Column) {
    let theme = &app.theme;
    let Some((state, _)) = app.typing.get(&open.jid) else { return };
    let mut spans = Vec::new();
    for dot in 0..3 {
        let light = app.motion.breath(1100.0, dot as f32 * 0.16);
        let color = paint::mix(theme.color(Token::Border), theme.color(Token::Text), light);
        spans.push(Span::styled("\u{2022}", Style::default().fg(color)));
    }
    spans.push(Span::raw(" "));
    if open.kind == ChatKind::Group {
        spans.push(Span::styled("somebody", theme.style(Token::Muted)));
    } else {
        spans.push(Span::styled(cut(&open.name, 24), Style::default().fg(person(theme, &open.jid))));
    }
    let doing = if *state == ChatPresenceState::Recording { " is recording a voice message" } else { " is typing" };
    spans.push(Span::styled(doing, theme.style(Token::Muted)));
    paint::write(buf, area.x + column.text, area.y, area.right(), &spans);
    let shown = app.motion.enter("typing", 220.0);
    paint::veil(buf, area, theme.paper(), 1.0 - shown);
}

/// something joney has to say, on a card that slides in under the header and leaves by
/// itself. it covers the oldest thing on screen rather than the newest
pub(super) fn notice(buf: &mut Buffer, app: &App, area: Rect) {
    let Some((said, tone, until)) = &app.toast else { return };
    let theme = &app.theme;
    let top = super::grid::title(area.height);
    let most = (area.width as usize).saturating_sub(8).min(60);
    let lines: Vec<String> = super::wrap(said, most).into_iter().take(4).collect();
    let wide = lines.iter().map(|line| cell_width(line)).max().unwrap_or(0) as u16 + 4;
    let tall = lines.len() as u16 + 2;
    if area.height < tall + top || area.width < wide + 1 {
        return;
    }
    let shown = app.motion.enter(&format!("notice:{said}"), 200.0);
    // the last quarter second is the way out
    let left = until.saturating_duration_since(std::time::Instant::now()).min(NOTICE).as_secs_f32();
    let shown = if app.motion.on() { shown.min((left / 0.25).clamp(0.0, 1.0)) } else { shown };
    let late = ((1.0 - shown) * 6.0).round() as u16;
    let card = Rect {
        x: area.right().saturating_sub(wide + 1) + late,
        y: area.y + top,
        width: wide.saturating_sub(late),
        height: tall,
    };
    paint::frame(buf, theme, card, theme.color(if *tone == Tone::Bad { Token::Danger } else { Token::Accent }));
    for (row, line) in lines.iter().enumerate() {
        let words = [Span::styled(line.clone(), theme.style(Token::TextStrong))];
        paint::write(buf, card.x + 2, card.y + 1 + row as u16, card.right().saturating_sub(1), &words);
    }
    paint::veil(buf, card, theme.paper(), 1.0 - shown);
}

/// Keep the page where it was when something new lands below it, and bring a
/// picked message into view.
fn settle(app: &App, open: &OpenChat, items: &[Item], reach: usize, page: usize) {
    let mut scroll = open.scroll.get();
    let newest = open.messages.last().map(|m| m.id.clone());
    if *open.tail.borrow() != newest {
        let before = open.tail.replace(newest);
        if scroll > 0 && let Some(before) = before {
            let is_it = |i: &Item| matches!(i, Item::Said(m, ..) if m.id == before);
            if items.iter().any(is_it) {
                scroll += items.iter().rev().take_while(|i| !is_it(i)).map(Item::tall).sum::<usize>();
            }
        }
    }
    if app.seek.take() && let Some(picked) = &open.picked {
        let is_it = |i: &Item| matches!(i, Item::Said(m, ..) if m.id == *picked);
        if let Some(at) = items.iter().position(is_it) {
            let below: usize = items[at + 1..].iter().map(Item::tall).sum();
            let top = below + items[at].tall();
            scroll = scroll.min(below).max((top + 1).saturating_sub(page));
        }
    }
    open.scroll.set(scroll.min(reach));
}

fn items<'a>(app: &App, open: &'a OpenChat, room: usize) -> Vec<Item<'a>> {
    let now = chrono::Utc::now().timestamp_millis();
    let mut cache = app.bubbles.borrow_mut();
    if cache.room != room {
        cache.known.clear();
        cache.room = room;
    }
    // layouts of chats long since closed
    if cache.known.len() > open.messages.len() * 2 + 400 {
        cache.known.retain(|id, _| open.messages.iter().any(|m| m.id == *id));
    }
    let mut out = Vec::with_capacity(open.messages.len() + 8);
    let mut today = String::new();
    let mut speaker: Option<&str> = None;
    for m in &open.messages {
        let on = day(m.ts, now);
        if on != today {
            out.push(Item::Chip(on.clone(), Token::Muted));
            today = on;
            speaker = None;
        }
        if open.fresh.as_ref() == Some(&m.id) {
            out.push(Item::Chip("New messages".into(), Token::Accent));
            speaker = None;
        }
        if matches!(m.kind, MessageKind::System | MessageKind::Call) {
            out.push(Item::Chip(clip(&gist(m), room), Token::Muted));
            speaker = None;
            continue;
        }
        let who = if m.from_me { "" } else { m.sender_jid.as_str() };
        let first = speaker != Some(who);
        let named = open.kind == ChatKind::Group && !m.from_me && first;
        speaker = Some(who);
        let failed = app.failed.contains(&m.id);
        let stamp = stamp(m, named, failed);
        let bubble = match cache.known.get(&m.id) {
            Some((known, bubble)) if *known == stamp => bubble.clone(),
            _ => {
                let answered = m.reply_to.as_ref().and_then(|id| open.messages.iter().find(|o| o.id == *id));
                let who = answered.map(|a| if a.from_me { "You".into() } else { name_of(a, open) });
                let bubble = Rc::new(lay(m, room, named, failed, who));
                cache.known.insert(m.id.clone(), (stamp, bubble.clone()));
                bubble
            }
        };
        out.push(Item::Said(m, bubble, first));
    }
    out
}

fn name_of(m: &Message, open: &OpenChat) -> String {
    if m.sender_name.is_empty() { open.name.clone() } else { m.sender_name.clone() }
}

/// Everything about a message that changes how it is laid out.
fn stamp(m: &Message, named: bool, failed: bool) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    (named, failed, m.kind as u8, &m.text, m.edited_at, m.starred, m.ack as u8, &m.reply_preview).hash(&mut h);
    if let Some(media) = &m.media {
        (media.state as u8, &media.local_path).hash(&mut h);
    }
    m.reactions.iter().for_each(|r| r.emoji.hash(&mut h));
    m.poll.iter().flat_map(|p| &p.options).for_each(|o| o.votes.hash(&mut h));
    h.finish()
}

fn lay(m: &Message, room: usize, named: bool, failed: bool, answered: Option<String>) -> Bubble {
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
        lines.extend(wrap(&dress(words.trim_end(), style, link), room).iter().map(|l| Line::Words(spans(l))));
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

/// Each emoji once, the first used first, and how many people used it.
fn reactions(m: &Message) -> Vec<(String, usize)> {
    let mut seen: Vec<(String, usize)> = Vec::new();
    for r in m.reactions.iter().filter(|r| !r.emoji.is_empty()) {
        match seen.iter_mut().find(|(emoji, _)| *emoji == r.emoji) {
            Some((_, count)) => *count += 1,
            None => seen.push((r.emoji.clone(), 1)),
        }
    }
    seen.truncate(5);
    seen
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

/// one message: its glass, and the words on it
#[allow(clippy::too_many_arguments)]
fn said(buf: &mut Buffer, app: &App, area: Rect, column: Column, top: i32, m: &Message, bubble: &Bubble, first: bool) {
    let theme = &app.theme;
    let open = app.open.as_ref();
    let wide = bubble.wide as u16;
    // where the words are; the glass goes a cell further each way
    let x = if m.from_me { area.right() - wide - 3 } else { area.x + column.text + column.hang + 1 };
    let shown = |row: usize| {
        let y = top + row as i32;
        (y >= i32::from(area.y) && y < i32::from(area.bottom())).then_some(y as u16)
    };
    let from = top.max(area.y.into()) as u16;
    let end = (top + bubble.lines.len() as i32).clamp(area.y.into(), area.bottom().into()) as u16;
    let spot = Rect::new(x - 1, from, wide + 2, end.saturating_sub(from));
    let picked = app.focus == Focus::Talk && open.is_some_and(|o| o.picked.as_ref() == Some(&m.id));
    let [mine, theirs] = tints(theme);
    let accent = theme.color(Token::Accent);
    let mut tint = if m.from_me { mine } else { theirs };
    if picked || over(app, spot) {
        tint = paint::mix(tint, theme.color(Token::TextStrong), 0.07);
    }
    let who = person(theme, &m.sender_jid);
    let ink = |c: Option<Color>| match c {
        Some(DIM) => theme.color(Token::Muted),
        Some(LINK) => theme.color(Token::Info),
        Some(READ) => theme.color(Token::Info),
        Some(BAD) => theme.color(Token::Danger),
        Some(WHO) => who,
        _ => theme.color(Token::Text),
    };
    let edge = x + wide;
    if !m.from_me
        && first
        && column.hang > 0
        && let Some(y) = shown(0)
    {
        let name = if open.is_some_and(|open| open.kind != ChatKind::Group) { open.map_or("", |open| &open.name) } else { &m.sender_name };
        let who = if open.is_some_and(|open| open.kind != ChatKind::Group) { person(theme, open.map_or("", |open| &open.jid)) } else { who };
        paint::write(buf, area.x + column.text, y, x, &[tile(theme, name, who)]);
    }
    let landed = app.motion.fired(&format!("landed:{}", m.id));
    let thick = THICK * landed;
    for (i, line) in bubble.lines.iter().enumerate() {
        let Some(y) = shown(i) else { continue };
        let quoted = matches!(line, Line::Quote(..));
        let tint = if quoted { paint::mix(tint, accent, 0.14) } else { tint };
        app.panes.borrow_mut().push(Pane { x, y, wide, tint, thick, shape: Shape::Row });
        match line {
            Line::Words(words) => {
                let words: Vec<Span> = words.iter().map(|span| Span::styled(span.content.as_ref(), span.style.fg(ink(span.style.fg)))).collect();
                paint::write(buf, x, y, edge, &words);
            }
            Line::Quote(words, who) => {
                let style = if *who { theme.bold(Token::Accent) } else { theme.style(Token::Muted) };
                paint::write(buf, x, y, edge, &[Span::styled("\u{258e} ", theme.style(Token::Accent)), Span::styled(words.as_str(), style)]);
            }
            Line::Photo => {}
        }
        if i + 1 == bubble.lines.len() {
            let words: Vec<Span> = bubble.foot.iter().map(|span| Span::styled(span.content.as_ref(), span.style.fg(ink(span.style.fg)))).collect();
            paint::write(buf, edge - paint::width_of(&words) as u16, y, edge, &words);
        }
        if picked {
            // the row the keys are on has the bar every picked thing has
            let bar = if m.from_me { edge + 1 } else { x - 2 };
            if buf.area.contains((bar, y).into()) {
                buf[(bar, y)].set_symbol(if m.from_me { "\u{258c}" } else { "\u{2590}" }).set_fg(accent);
            }
        }
    }
    if let Some((path, size)) = &bubble.photo {
        let from = bubble.lines.iter().position(|l| matches!(l, Line::Photo)).unwrap_or(0);
        let picture = app.pictures.borrow_mut().get(path, *size);
        for row in 0..size.1 {
            let Some(y) = shown(from + usize::from(row)) else { continue };
            if picture.is_some() && app.popup.is_none() {
                app.photos.borrow_mut().push(Rect::new(x, y, size.0, 1));
            }
            for column in 0..size.0 {
                let (over, under) = match &picture {
                    Some(p) if column < p.columns && row < p.rows => p.cell(column, row),
                    Some(_) => continue,
                    None => (theme.color(Token::Border), theme.color(Token::Border)),
                };
                buf[(x + column, y)].set_symbol("\u{2580}").set_fg(over).set_bg(under);
            }
            if picture.is_none() && row == size.1 / 2 {
                centre(buf, Rect::new(x, y, size.0, 1), y, &[Span::styled(" loading ", theme.style(Token::Text))]);
            }
        }
    }
    if let Some(y) = shown(bubble.lines.len()) {
        app.panes.borrow_mut().push(Pane { x, y, wide, tint, thick, shape: Shape::Foot });
        chips(buf, app, m, bubble, Rect::new(x, y, wide, 1), area);
    }
    // one that has just come in arrives out of the page
    if landed < 1.0 {
        paint::veil(buf, spot, theme.paper(), 1.0 - landed);
    }
    hit(app, spot, Hit::Message(m.id.clone()));
}

/// what people thought of it, as chips hanging off the bottom of the glass
fn chips(buf: &mut Buffer, app: &App, m: &Message, bubble: &Bubble, foot: Rect, area: Rect) {
    let theme = &app.theme;
    let words = theme.color(Token::Info);
    let new = 1.0 - app.motion.fired(&format!("react:{}", m.id));
    let chip = Style::default().bg(theme.wash(words, theme.color(Token::TextStrong), 0.18 + 0.32 * new));
    let mut spans = Vec::new();
    for (emoji, count) in &bubble.reactions {
        if !spans.is_empty() {
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(format!(" {emoji} "), chip.fg(theme.color(Token::Text))));
        if *count > 1 {
            spans.push(Span::styled(format!("{count} "), chip.fg(theme.color(Token::TextStrong)).add_modifier(BOLD)));
        }
    }
    let wide = paint::width_of(&spans) as u16;
    let x = if m.from_me { (foot.right()).saturating_sub(wide).max(area.x + 2) } else { foot.x };
    let mut at = x;
    for span in &spans {
        // the gap between two chips is still the edge of the glass
        let next = at + cell_width(&span.content) as u16;
        if span.content != " " {
            paint::write(buf, at, foot.y, area.right() - 1, std::slice::from_ref(span));
        }
        at = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(words: &str) -> Message {
        let mut m = Message::new("a", "c@s.whatsapp.net", 1_700_000_000_000);
        m.text = Some(words.into());
        m
    }

    #[test]
    fn the_time_shares_the_last_line_when_there_is_room() {
        assert_eq!(lay(&text("ok"), 40, false, false, None).lines.len(), 1);
        assert_eq!(lay(&text(&"x".repeat(38)), 40, false, false, None).lines.len(), 2);
    }

    #[test]
    fn nothing_in_a_bubble_is_wider_than_it() {
        let mut m = text("some words, and a_very_long_thing_with_no_spaces_in_it_at_all");
        m.reply_preview = Some("what was said before, which went on for quite a while".into());
        m.sender_name = "Somebody With A Long Name".into();
        for room in [8, 13, 24, 64] {
            let b = lay(&m, room, true, false, Some("Somebody Else Entirely".into()));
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
    fn reactions_are_counted_once_each() {
        let mut m = text("x");
        for emoji in ["👍", "👍", "🔥"] {
            m.reactions.push(joney_protocol::Reaction { emoji: emoji.into(), sender_jid: "a".into(), sender_name: "a".into(), ts: 0 });
        }
        assert_eq!(reactions(&m), [("👍".to_owned(), 2), ("🔥".to_owned(), 1)]);
    }

    #[test]
    fn a_photo_keeps_its_shape_and_fits() {
        assert_eq!(fit(1600, 900, 64), (44, 12));
        assert_eq!(fit(900, 1600, 64), (15, 14));
        assert_eq!(fit(1600, 900, 20).0, 20);
    }
}
