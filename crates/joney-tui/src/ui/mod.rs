//! The screen: chats on the left, the conversation on the right, a line of help
//! along the bottom. Each part is drawn by its own file, all of them with a
//! [`Pen`], which also notes what can be clicked and where.

mod list;
mod over;
pub mod talk;
mod write;

use joney_protocol::{BridgeConnState, Chat, Message, MessageKind, Timestamp};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, Borders, Widget};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{App, Focus, Hit, Tone};
use crate::color::Rgb;
use crate::popup::Act;
use crate::text::{clip, initials, width};
use crate::themes::{Skin, THEMES, Wall};
use crate::{scenery, wallpaper};

/// Narrower than this there is room for one side at a time.
const TWO_SIDES: u16 = 80;
/// From this tall there is room for some air.
const AIRY: u16 = 28;

/// How much of its own colour a pane of glass has; the rest is the wallpaper behind it.
pub(crate) const BUBBLE: f32 = 0.7;
pub(crate) const PANE: f32 = 0.84;

pub(crate) const BOLD: Modifier = Modifier::BOLD;
pub(crate) const PLAIN: Modifier = Modifier::empty();

pub(crate) struct Pen<'a> {
    pub buf: &'a mut Buffer,
    pub app: &'a App,
    pub s: Skin,
    pub now: Timestamp,
    /// Where to put the terminal's own cursor.
    pub cursor: Option<(u16, u16)>,
    /// Whether what is being drawn can be pointed at just now.
    live: bool,
}

impl Pen<'_> {
    pub fn fill(&mut self, area: Rect, color: Rgb) {
        let area = area.intersection(self.buf.area);
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                let cell = &mut self.buf[(x, y)];
                cell.reset();
                cell.set_bg(color.into());
            }
        }
    }

    /// What is behind the dots of a cell that `mask` picks, as one colour.
    fn behind(&self, x: u16, y: u16, mask: u8) -> Rgb {
        let cell = &self.buf[(x, y)];
        let (ink, ground) = (rgb(cell.fg, self.s.side), rgb(cell.bg, self.s.side));
        let bits = wallpaper::bits(cell.symbol()).unwrap_or(0);
        if mask == 0 { ground } else { ground.to(ink, (bits & mask).count_ones() as f32 / mask.count_ones() as f32) }
    }

    /// Lay tinted glass over an area. What is behind keeps its shape and loses
    /// most of its colour.
    pub fn glass(&mut self, area: Rect, tint: Rgb, thick: f32) {
        let area = area.intersection(self.buf.area);
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                let side = self.s.side;
                let cell = &mut self.buf[(x, y)];
                let (ink, ground) = (rgb(cell.fg, side).to(tint, thick), rgb(cell.bg, side).to(tint, thick));
                if wallpaper::bits(cell.symbol()).is_none() {
                    cell.reset();
                }
                cell.set_fg(ink.into()).set_bg(ground.into());
            }
        }
    }

    /// Glass over only the part of a cell that a block character fills, and more
    /// glass over the rest of it if that is wanted.
    pub fn edge(&mut self, x: u16, y: u16, glyph: &str, tint: (Rgb, f32), rest: Option<(Rgb, f32)>) {
        if !self.buf.area.contains((x, y).into()) {
            return;
        }
        let mask = wallpaper::bits(glyph).unwrap_or(0xff);
        let ink = self.behind(x, y, mask).to(tint.0, tint.1);
        let ground = self.behind(x, y, !mask);
        let ground = rest.map_or(ground, |(tint, thick)| ground.to(tint, thick));
        self.buf[(x, y)].set_symbol(glyph).set_fg(ink.into()).set_bg(ground.into());
    }

    /// Write words on whatever is there, and say where they ended. What is behind
    /// a letter becomes one colour, and the ink moves if it could not be read on it.
    pub fn put(&mut self, x: u16, y: u16, room: usize, words: &str, ink: Rgb, how: Modifier) -> u16 {
        self.styled(x, y, room, words, Style::new().fg(ink.into()).add_modifier(how))
    }

    pub fn styled(&mut self, x: u16, y: u16, room: usize, words: &str, style: Style) -> u16 {
        let edge = usize::from(x).saturating_add(room).min(self.buf.area.right().into());
        let mut at = usize::from(x);
        if y >= self.buf.area.bottom() {
            return x;
        }
        let (from, end) = (x, (at + width(words)).min(edge) as u16);
        let mut grounds: Vec<Rgb> = Vec::new();
        for x in from..end {
            let clear = wallpaper::bits(self.buf[(x, y)].symbol()).is_none_or(|b| b == 0);
            let ground = if clear { rgb(self.buf[(x, y)].bg, self.s.side) } else { self.behind(x, y, 0xff) };
            if !clear {
                self.buf[(x, y)].set_symbol(" ").set_bg(ground.into());
            }
            if grounds.last() != Some(&ground) {
                grounds.push(ground);
            }
        }
        let style = match style.fg {
            Some(ink) if !grounds.is_empty() => style.fg(rgb(ink, self.s.text).readable_on(&grounds, 4.5).into()),
            _ => style,
        };
        for g in words.graphemes(true) {
            let wide = width(g);
            if wide == 0 {
                continue;
            }
            if at + wide > edge {
                break;
            }
            self.buf[(at as u16, y)].set_symbol(g).set_style(style);
            // the cell a wide one also covers keeps the ground it had
            for hidden in at + 1..at + wide {
                self.buf[(hidden as u16, y)].set_symbol(" ").set_style(style);
            }
            at += wide;
        }
        at as u16
    }

    /// One cell, with its ground left alone.
    pub fn mark(&mut self, x: u16, y: u16, glyph: &str, ink: Rgb) {
        self.edge(x, y, glyph, (ink, 1.0), None);
    }

    pub fn hit(&mut self, area: Rect, hit: Hit) {
        self.app.hits.borrow_mut().push((area, hit));
    }

    pub fn over(&self, area: Rect) -> bool {
        self.live && self.app.pointer.is_some_and(|p| area.contains(p.into()))
    }

    /// Words on a tab with soft ends. It is `width + 2` cells wide.
    pub fn pill(&mut self, x: u16, y: u16, words: &str, ink: Rgb, ground: Rgb, how: Modifier) -> Rect {
        let wide = width(words) as u16;
        let area = Rect::new(x, y, wide + 2, 1);
        self.panel(area, ground);
        self.put(x + 1, y, wide.into(), words, ink, how);
        area
    }

    /// A pill that does something and lights under the pointer.
    pub fn button(&mut self, x: u16, y: u16, words: &str, ground: Rgb, act: Act) -> Rect {
        let area = Rect::new(x, y, width(words) as u16 + 2, 1);
        if self.over(area) {
            self.pill(x, y, words, self.s.on_accent, self.s.accent, BOLD);
        } else {
            self.pill(x, y, words, self.s.accent, ground, PLAIN);
        }
        self.hit(area, Hit::Do(act));
        area
    }

    /// Four cells by a row and a half: somebody's initials on their own colour.
    pub fn avatar(&mut self, x: u16, y: u16, jid: &str, name: &str) {
        // a picture that has been fetched is drawn instead of the letters; the
        // letters are what is shown when there is none, which is most of the time
        let mut cells = None;
        if let Some(picture) = self.app.avatars.get(jid) {
            let mut grid = [([0u8; 3], [0u8; 3]); 8];
            for row in 0..2u16 {
                for col in 0..4u16 {
                    grid[(row * 4 + col) as usize] = picture.cell_in(col, row, 4, 2);
                }
            }
            cells = Some(grid);
        }
        if let Some(grid) = cells {
            for row in 0..2u16 {
                for col in 0..4u16 {
                    let (top, bottom) = grid[(row * 4 + col) as usize];
                    if let Some(cell) = self.buf.cell_mut((x + col, y + row)) {
                        cell.set_symbol("\u{2580}");
                        cell.set_fg(ratatui::style::Color::Rgb(top[0], top[1], top[2]));
                        cell.set_bg(ratatui::style::Color::Rgb(bottom[0], bottom[1], bottom[2]));
                    }
                }
            }
            return;
        }
        let color = self.s.person(jid);
        let letters = initials(name);
        self.fill(Rect::new(x, y, 4, 1), color);
        let ink = if color.against(crate::color::BLACK) > color.against(crate::color::WHITE) {
            color.to(crate::color::BLACK, 0.88)
        } else {
            crate::color::WHITE
        };
        self.put(x + if width(&letters) == 1 { 2 } else { 1 }, y, 2, &letters, ink, BOLD);
        for i in 0..4 {
            self.mark(x + i, y + 1, "▀", color);
        }
    }

    /// Put a panel's soft edges round an area, inside it.
    pub fn panel(&mut self, area: Rect, color: Rgb) -> Rect {
        let inner = self.pane(area, color, 1.0);
        self.fill(inner, color);
        inner
    }

    /// The same, of glass.
    pub fn pane(&mut self, area: Rect, color: Rgb, thick: f32) -> Rect {
        let inner = Rect::new(area.x + 1, area.y, area.width.saturating_sub(2), area.height);
        self.glass(inner, color, thick);
        for y in area.top()..area.bottom() {
            self.edge(area.x, y, "▐", (color, thick), None);
            self.edge(area.right().saturating_sub(1), y, "▌", (color, thick), None);
        }
        inner
    }
}

fn rgb(color: Color, otherwise: Rgb) -> Rgb {
    if let Color::Rgb(r, g, b) = color { Rgb(r.into(), g.into(), b.into()) } else { otherwise }
}

pub fn draw(frame: &mut Frame, app: &App) {
    app.hits.borrow_mut().clear();
    let area = frame.area();
    let mut pen = Pen {
        buf: frame.buffer_mut(),
        app,
        s: app.skin(),
        now: chrono::Utc::now().timestamp_millis(),
        cursor: None,
        live: app.popup.is_none(),
    };
    pen.fill(area, pen.s.side);
    if area.width < 24 || area.height < 8 {
        pen.put(area.x, area.y, area.width.into(), "Make me a little bigger", pen.s.text, PLAIN);
        return;
    }
    let body = Rect { height: area.height - 1, ..area };
    let line = Rect { y: area.bottom() - 1, height: 1, ..area };
    let (left, right) = if app.linking.is_some() { (None, Some(body)) } else { sides(app, body) };
    let talk = right.map(|right| parts(app, right));
    // the wallpaper is behind everything, and everything else is on glass
    let mut words: Vec<Rect> = left.into_iter().chain([line]).collect();
    words.extend(talk.iter().flat_map(|t| [t.head, t.foot]).filter(|r| !r.is_empty()));
    words.extend(app.words.borrow_mut().drain(..));
    behind(&mut pen, area, talk.as_ref().map_or(Rect::ZERO, |t| t.middle), &words);
    if app.linking.is_some() {
        over::linking(&mut pen, body);
    } else {
        if let Some(left) = left {
            pen.glass(left, pen.s.side, PANE);
            list::draw(&mut pen, left);
        }
        if let Some(talk) = talk {
            conversation(&mut pen, &talk);
        }
    }
    pen.glass(line, pen.s.side, PANE);
    footer(&mut pen, line);
    toast(&mut pen, body);
    if let Some(composer) = &app.status {
        pen.cursor = None;
        pen.live = true;
        composer.draw(pen.buf, body, &pen.s);
    }
    if let Some(card) = &app.contact {
        pen.cursor = None;
        pen.live = true;
        let avatar = app.avatars.get(&card.jid);
        card.draw(pen.buf, body, &pen.s, avatar);
    }
    if let Some(card) = &app.accounts_card {
        pen.cursor = None;
        pen.live = true;
        card.draw(pen.buf, body, &pen.s, &app.accounts);
    }
    if let Some(card) = &app.channels {
        pen.cursor = None;
        pen.live = true;
        card.draw(pen.buf, body, &pen.s);
    }
    if let Some(card) = &app.channel {
        pen.cursor = None;
        pen.live = true;
        card.draw_with(pen.buf, body, &pen.s, app.avatars.get(&card.id));
    }
    if let Some(card) = &app.settings {
        pen.cursor = None;
        pen.live = true;
        card.draw(pen.buf, body, &pen.s);
    }
    if let Some(card) = &app.diagnostics {
        pen.cursor = None;
        pen.live = true;
        card.draw(pen.buf, body, &pen.s);
    }
    if let Some(card) = &app.info {
        pen.cursor = None;
        pen.live = true;
        card.draw(pen.buf, body, &pen.s);
    }
    if let Some(card) = &app.labels {
        pen.cursor = None;
        pen.live = true;
        card.draw(pen.buf, body, &pen.s);
    }
    if let Some(picker) = &app.disappearing {
        pen.cursor = None;
        pen.live = true;
        picker.draw(pen.buf, body, &pen.s);
    }
    if let Some(card) = &app.group_create {
        pen.cursor = None;
        pen.live = true;
        card.draw(pen.buf, body, &pen.s);
    }
    if let Some(picker) = &app.poll_vote {
        pen.cursor = None;
        pen.live = true;
        picker.draw(pen.buf, body, &pen.s);
    }
    if let Some(box_) = &app.jump {
        pen.cursor = None;
        pen.live = true;
        box_.draw(pen.buf, body, &pen.s);
    }
    if let Some(card) = &app.blocked {
        pen.cursor = None;
        pen.live = true;
        card.draw(pen.buf, body, &pen.s);
    }
    if let Some(list) = &app.starred {
        pen.cursor = None;
        pen.live = true;
        list.draw(pen.buf, body, &pen.s);
    }
    if let Some(card) = &app.group {
        pen.cursor = None;
        pen.live = true;
        card.draw_with(pen.buf, body, &pen.s, app.avatars.get(&card.jid));
    }
    if app.popup.is_some() {
        pen.cursor = None;
        pen.live = true;
        over::popup(&mut pen, body);
    }
    if let Some(at) = pen.cursor {
        frame.set_cursor_position(at);
    }
}

/// Which sides are showing, and where.
fn sides(app: &App, body: Rect) -> (Option<Rect>, Option<Rect>) {
    if body.width < TWO_SIDES {
        return if app.open.is_some() && app.focus != Focus::List { (None, Some(body)) } else { (Some(body), None) };
    }
    let wide = (body.width * 32 / 100).clamp(30, 44);
    (Some(Rect { width: wide, ..body }), Some(Rect { x: body.x + wide, width: body.width - wide, ..body }))
}

/// The parts of an open conversation. With none open it is all middle.
struct Talk {
    head: Rect,
    middle: Rect,
    foot: Rect,
}

fn parts(app: &App, area: Rect) -> Talk {
    if app.open.is_none() || app.linking.is_some() {
        return Talk { head: Rect::ZERO, middle: area, foot: Rect::ZERO };
    }
    let head = Rect { height: if area.height >= AIRY { 3 } else { 2 }, ..area };
    let foot = write::height(app, area);
    let middle = Rect { y: head.bottom(), height: area.height.saturating_sub(head.height + foot), ..area };
    Talk { head, middle, foot: Rect { y: middle.bottom(), height: foot, ..area } }
}

/// The wallpaper, over the whole window.
fn behind(pen: &mut Pen, area: Rect, page: Rect, words: &[Rect]) {
    let (app, clock) = (pen.app, &pen.app.clock);
    // with motion off nothing fades in: it is there
    let shown = if app.motion.on.get() { clock.shown() } else { 1.0 };
    match THEMES[app.theme].wall {
        Wall::Own(scene) => wallpaper::paint(pen.buf, area, scene, &pen.s, clock.time, shown),
        Wall::Living(scene) => app.world.borrow_mut().draw(
            pen.buf,
            area,
            &scenery::Frame {
                scene,
                paper: pen.s.paper,
                coarse: !wallpaper::fine(),
                page,
                words,
                seconds: clock.time,
                shown,
                clock: app.motion.on.get().then_some(clock.run),
            },
        ),
    }
}

fn conversation(pen: &mut Pen, talk: &Talk) {
    let Some(open) = &pen.app.open else { return welcome(pen, talk.middle) };
    talk::draw(pen, talk.middle, open);
    header(pen, talk.head, open);
    write::draw(pen, talk.foot);
}

fn header(pen: &mut Pen, area: Rect, open: &crate::app::OpenChat) {
    let s = pen.s;
    pen.glass(area, s.panel, PANE);
    let y = area.bottom() - 2;
    let mut x = area.x + 2;
    if area.width == pen.buf.area.width && area.width < TWO_SIDES {
        let back = pen.pill(area.x + 1, y, "‹", s.accent, s.theirs, BOLD);
        pen.app.hits.borrow_mut().push((back, Hit::Search));
        x = back.right() + 1;
    }
    pen.avatar(x, y, &open.jid, &open.name);
    x += 6;
    let menu = area.right().saturating_sub(9);
    pen.button(menu, y, " Menu ", s.theirs, Act::ChatMenu(open.jid.clone()));
    let find = menu.saturating_sub(11);
    let mut room = menu.saturating_sub(x + 1);
    if area.width > 44 {
        pen.button(find, y, " Search ", s.theirs, Act::Find);
        room = find.saturating_sub(x + 1);
    }
    pen.put(x, y, room.into(), &clip(&open.name, room.into()), s.text, BOLD);
    let (about, ink) = about(pen, open);
    let room = area.right().saturating_sub(x + 2);
    pen.put(x, y + 1, room.into(), &clip(&about, room.into()), ink, PLAIN);
}

/// What the other side is up to, under their name.
fn about(pen: &Pen, open: &crate::app::OpenChat) -> (String, Rgb) {
    use joney_protocol::{ChatKind, ChatPresenceState as P};
    let (app, s) = (pen.app, &pen.s);
    // the find line takes the slot under the name while it is open, because it
    // is what the person is looking at
    if let Some(find) = &app.find {
        return (find.line(), s.dim);
    }
    if let Some((state, _)) = app.typing.get(&open.jid) {
        return (if *state == P::Recording { "recording a voice message…" } else { "typing…" }.into(), s.good);
    }
    match open.kind {
        ChatKind::Group => match app.members.get(&open.jid) {
            Some(n) => (format!("{n} people"), s.dim),
            None => ("Group".into(), s.dim),
        },
        ChatKind::Channel => ("Channel".into(), s.dim),
        _ => match app.online.get(&open.jid) {
            Some((true, _)) => ("online".into(), s.good),
            Some((false, Some(seen))) => {
                let day = crate::app::day(*seen, pen.now).to_lowercase();
                (format!("last seen {day} at {}", crate::app::clock(*seen)), s.dim)
            }
            _ => (phone(&open.jid), s.dim),
        },
    }
}

/// The number as a person reads it: the country code, then the rest in the
/// groups WhatsApp shows. The two shapes joney's own numbers come in are the
/// Indian one and the North American one; anything else is grouped in fours,
/// since this client carries no numbering plan of its own.
pub(crate) fn phone(number: &str) -> String {
    let source = match number.split_once('@') {
        Some((user, host)) => {
            if host.starts_with("s.whatsapp.net") || host == "c.us" {
                user
            } else {
                return String::new();
            }
        }
        None => number,
    };
    let digits: String = source.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 8 {
        return source.trim().to_string();
    }
    let (code, rest) = if digits.len() == 12 && digits.starts_with("91") {
        ("91", &digits[2..])
    } else if digits.len() == 11 && digits.starts_with('1') {
        ("1", &digits[1..])
    } else if digits.len() > 10 {
        digits.split_at(digits.len() - 10)
    } else {
        ("", digits.as_str())
    };
    let grouped = match (code, rest.len()) {
        ("91", 10) => format!("{} {}", &rest[..5], &rest[5..]),
        ("1", 10) => format!("{} {} {}", &rest[..3], &rest[3..6], &rest[6..]),
        _ => {
            let mut out = String::new();
            let mut at = 0;
            while at < rest.len() {
                if !out.is_empty() {
                    out.push(' ');
                }
                let end = (at + 4).min(rest.len());
                out.push_str(&rest[at..end]);
                at = end;
            }
            out
        }
    };
    if code.is_empty() {
        grouped
    } else {
        format!("+{code} {grouped}")
    }
}

/// What there is to see before a chat is opened.
fn welcome(pen: &mut Pen, area: Rect) {
    let s = pen.s;
    let lines: [(&str, Rgb, Modifier); 5] = if pen.app.loaded {
        [
            ("Hello!", s.accent, BOLD),
            ("", s.text, PLAIN),
            ("Pick a chat on the left to open it,", s.text, PLAIN),
            ("or just start typing somebody's name.", s.text, PLAIN),
            ("", s.text, PLAIN),
        ]
    } else {
        [
            ("Hello!", s.accent, BOLD),
            ("", s.text, PLAIN),
            ("Getting your chats…", s.text, PLAIN),
            ("", s.text, PLAIN),
            ("", s.text, PLAIN),
        ]
    };
    let wide = 44.min(area.width.saturating_sub(2));
    let tall = 8.min(area.height);
    // low down, so that the best of the wallpaper is above it
    let y = area.bottom() - tall - (area.height - tall).min(2);
    let card = Rect::new(area.x + (area.width - wide) / 2, y, wide, tall);
    pen.app.words.borrow_mut().push(card);
    let inner = pen.pane(card, s.panel, PANE);
    for (i, (words, ink, how)) in lines.iter().enumerate() {
        middle(pen, inner, inner.y + 1 + i as u16, words, *ink, *how);
    }
    if pen.app.loaded && tall == 8 {
        let x = inner.x + (inner.width.saturating_sub(31)) / 2;
        let new = pen.button(x, inner.y + 6, " + New chat ", s.theirs, Act::NewChat);
        pen.button(new.right() + 1, inner.y + 6, " Pick a theme ", s.theirs, Act::Themes);
    }
}

pub(crate) fn middle(pen: &mut Pen, area: Rect, y: u16, words: &str, ink: Rgb, how: Modifier) {
    let words = clip(words, area.width.into());
    let x = area.x + (area.width - width(&words) as u16) / 2;
    pen.put(x, y, area.width.into(), &words, ink, how);
}

/// The keys that work right now, and whether joney is connected.
fn footer(pen: &mut Pen, area: Rect) {
    let (app, s) = (pen.app, pen.s);
    let (light, words) = match app.link {
        BridgeConnState::Ok => (s.good, "connected"),
        BridgeConnState::Offline => (s.bad, "offline"),
        BridgeConnState::Reconnecting => (s.warn, "connecting…"),
        BridgeConnState::LoggedOut => (s.bad, "not linked"),
    };
    let mut right = area.right().saturating_sub(width(words) as u16 + 2);
    pen.put(right, area.y, 20, words, s.dim, PLAIN);
    pen.put(right.saturating_sub(2), area.y, 1, "●", light, PLAIN);
    right = right.saturating_sub(5);
    let theme = THEMES[app.theme].name;
    let wide = width(theme) as u16 + 3;
    if area.width > 60 {
        right = right.saturating_sub(wide);
        let spot = Rect::new(right, area.y, wide, 1);
        let ink = if pen.over(spot) { s.accent } else { s.dim };
        let x = pen.put(right, area.y, 3, "F2 ", s.accent, PLAIN);
        pen.put(x, area.y, 12, theme, ink, PLAIN);
        pen.hit(spot, Hit::Do(Act::Themes));
        right = right.saturating_sub(2);
    }
    let hints: &[(&str, &str)] = if let Some(popup) = &app.popup {
        over::hints(popup)
    } else if app.linking.is_some() {
        &[("Enter", "use my phone number"), ("Esc", "not now")]
    } else {
        match app.focus {
            Focus::List if !app.query.text.is_empty() => &[("Enter", "open"), ("Esc", "stop searching"), ("↑↓", "choose")],
            Focus::List => &[("↑↓", "choose"), ("Enter", "open"), ("type", "to search"), ("F1", "help")],
            Focus::Talk => &[("Enter", "reply, react and more"), ("↑↓", "choose"), ("Esc", "back to writing")],
            Focus::Write if app.editing.is_some() => &[("Enter", "save"), ("Esc", "leave it as it was")],
            Focus::Write if app.replying.is_some() => &[("Enter", "send reply"), ("Esc", "don't reply")],
            Focus::Write => &[("Enter", "send"), ("↑", "choose a message"), ("Esc", "chats"), ("F1", "help")],
        }
    };
    let mut x = area.x + 2;
    for (key, what) in hints {
        // a hint cut in half is worse than none
        if x + (width(key) + width(what) + 1) as u16 > right {
            break;
        }
        x = pen.put(x, area.y, 20, key, s.accent, PLAIN);
        x = pen.put(x + 1, area.y, 40, what, s.dim, PLAIN) + 3;
    }
}

fn toast(pen: &mut Pen, body: Rect) {
    let app = pen.app;
    let Some((words, tone, _)) = &app.toast else { return };
    let words = clip(words, usize::from(body.width).saturating_sub(8).min(70));
    let wide = width(&words) as u16 + 4;
    let ground = if *tone == Tone::Bad { pen.s.bad } else { pen.s.accent };
    let ink = if ground.against(crate::color::BLACK) > ground.against(crate::color::WHITE) {
        ground.to(crate::color::BLACK, 0.88)
    } else {
        crate::color::WHITE
    };
    let shown = app.motion.spring(&format!("toast:{words}"), 0.0, 1.0, crate::motion::QUICK);
    let y = (body.y + 4).saturating_sub(((1.0 - shown) * 3.0).round() as u16);
    pen.pill(body.right().saturating_sub(wide + 2), y, &format!(" {words} "), ink, ground, PLAIN);
}

/// The box a card draws itself in: the frame's own chrome in the theme's own
/// colours, with the card's name on its top edge. The cards predate the Pen, so
/// this is the one place that turns a rect and a title into what they expect -
/// which is also why they follow a theme change at all.
pub(crate) fn card(buf: &mut Buffer, area: Rect, title: &str, s: &Skin) -> Rect {
    let area = area.intersection(buf.area);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_symbol(" ");
                cell.set_fg(s.text.into());
                cell.set_bg(s.panel.into());
            }
        }
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(s.line.into()));
    let inner = block.inner(area);
    block.render(area, buf);
    buf.set_string(area.x + 2, area.y, title, Style::default().fg(s.accent.into()));
    inner
}
/// Cut a line to `room` columns, with the cut marked. The cards were written
/// against a `truncate` of their own; this is the same job done by the text
/// module's own clipping, so there is one way to cut a line rather than two.
pub(crate) fn truncate(text: &str, room: usize) -> String {
    clip(text, room)
}

/// The number out of a jid: what a person is called when there is no name.
pub(crate) fn bare_jid(jid: &str) -> String {
    let number = jid.split('@').next().unwrap_or(jid);
    if number.chars().all(|c| c.is_ascii_digit()) && !number.is_empty() {
        format!("+{number}")
    } else {
        number.to_string()
    }
}

/// "1 earlier version", "2 earlier versions" - the count and the word that goes
/// with it, so no screen has to spell the plural itself.
pub(crate) fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// One line saying what a message is, in the app's own words for it.
pub(crate) fn body_text(m: &Message) -> String {
    let said = m
        .text
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if !said.is_empty() {
        return said;
    }
    match m.kind {
        MessageKind::Image | MessageKind::Video | MessageKind::Gif => String::from("[photo]"),
        MessageKind::Voice | MessageKind::Audio => String::from("[voice note]"),
        MessageKind::Sticker => String::from("[sticker]"),
        _ => String::from("[no text]"),
    }
}

pub(crate) fn muted(chat: &Chat, now: Timestamp) -> bool {
    chat.muted_until.is_some_and(|until| until > now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen(app: &App) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(110, 34)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn a_theme_put_on_with_motion_off_has_its_wallpaper() {
        for theme in 0..THEMES.len() {
            let mut app = App::default();
            app.wear(theme);
            let painted = screen(&app).content.iter().filter(|c| wallpaper::bits(c.symbol()).is_some_and(|b| b != 0)).count();
            assert!(painted > 300, "{} has {painted} painted cells", THEMES[theme].name);
        }
    }

    /// Black and white behind the glass is worse than any wallpaper.
    #[test]
    fn words_on_glass_can_be_read_whatever_is_behind_it() {
        let app = App::default();
        for theme in &THEMES {
            let s = Skin::of(theme);
            for (tint, ink) in [(s.mine, s.text), (s.theirs, s.text), (s.theirs, s.dim), (s.panel, s.dim)] {
                for (over, under) in [(crate::color::BLACK, crate::color::WHITE), (s.paints[0], s.paints[1]), (s.paints[2], s.paper)] {
                    let area = Rect::new(0, 0, 20, 1);
                    let mut buf = Buffer::empty(area);
                    for x in 0..20 {
                        buf[(x, 0)].set_symbol("▀").set_fg(over.into()).set_bg(under.into());
                    }
                    let mut pen = Pen { buf: &mut buf, app: &app, s, now: 0, cursor: None, live: false };
                    pen.glass(area, tint, BUBBLE);
                    pen.put(0, 0, 20, "words on the glass", ink, PLAIN);
                    for x in 0..18 {
                        let cell = &buf[(x, 0)];
                        let got = rgb(cell.fg, s.text).against(rgb(cell.bg, s.side));
                        assert!(got > 4.4, "{}: {got:.2}", theme.name);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod phone_shapes {
    use super::phone;

    #[test]
    fn one_number_reads_the_same_from_a_jid_and_from_a_formatted_string() {
        assert_eq!(phone("919876543210@s.whatsapp.net"), "+91 98765 43210");
        assert_eq!(phone("+91 98765 43210"), "+91 98765 43210");
        assert_eq!(phone("919800000001"), "+91 98000 00001");
    }

    #[test]
    fn a_number_that_is_not_a_number_is_left_alone() {
        assert_eq!(phone("Rachael"), "Rachael");
        assert_eq!(phone(""), "");
    }
}