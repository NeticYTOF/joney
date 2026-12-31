//! Drawing. Everything here reads from [`App`] and writes to the frame.
//!
//! Everything is where WhatsApp Web has it, painted the way janem paints. The idea the whole of it hangs on is
//! glazed tile on whatever the terminal has behind it: only a panel is ever filled. A person
//! is a tile of their own colour, the accent is you, and what was said is on glass, with the
//! look's scene going by behind it.

mod glass;
mod grid;
mod login;
mod popup;
mod side;
mod status;
pub mod talk;
pub(crate) mod text;
mod write;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::app::{App, Focus, Hit};
use crate::paint;
use crate::theme::{Theme, Token};

pub use glass::{Pane, Shape};
pub(crate) use popup::Leaving;
pub(crate) use talk::tints;
pub(crate) use text::cell_width;
use text::{fit, wrap};

/// Where the last frame put things.
#[derive(Debug, Default, Clone, Copy)]
pub struct Regions {
    pub window: Rect,
    /// the whole column of the conversation, and the part of it that is only messages
    pub talk: Rect,
    pub messages: Rect,
    pub composer: Rect,
}

/// the colour that is a person's, wherever their name is written
pub(crate) fn person(theme: &Theme, jid: &str) -> Color {
    // FNV-1a: small, and the same on every machine and every run
    let hash = jid.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    theme.hue(u64::from(hash >> 7))
}

/// the tile beside what somebody says: their first letter on their colour
fn tile(theme: &Theme, name: &str, color: Color) -> Span<'static> {
    let first = name.chars().find(|ch| ch.is_alphanumeric()).unwrap_or('\u{2022}');
    let letter: String = first.to_uppercase().collect();
    let letter = if cell_width(&letter) == 1 { format!(" {letter} ") } else { fit(&format!("{letter} "), 3) };
    Span::styled(letter, Style::default().fg(theme.paper()).bg(color).add_modifier(Modifier::BOLD))
}

/// where the words of the conversation start and how long a line of them is. the
/// composer and the title line up with it
#[derive(Debug, Clone, Copy)]
struct Column {
    /// how far into the pane the words start
    text: u16,
    /// how much further in a message starts, with whose it is beside it
    hang: u16,
    /// how long a line of words is
    measure: u16,
}

impl Column {
    /// in a group each run of messages has a picture beside it
    fn of(width: u16, group: bool) -> Self {
        let text = 2;
        Self { text, hang: if group && width >= 50 { 4 } else { 0 }, measure: width.saturating_sub(text + 2).max(10) }
    }
}

/// note something that can be clicked
fn hit(app: &App, area: Rect, what: Hit) {
    app.hits.borrow_mut().push((area, what));
}

/// whether the pointer is on something in the room, which it is not while a popup is up
fn over(app: &App, area: Rect) -> bool {
    app.popup.is_none() && pointed(app, area)
}

fn pointed(app: &App, area: Rect) -> bool {
    app.pointer.is_some_and(|at| area.contains(at.into()))
}

/// a row the pointer is on warms a little
fn warm(buf: &mut Buffer, theme: &Theme, area: Rect) {
    let ground = theme.wash(theme.color(Token::Accent), theme.color(Token::Faint), 0.12);
    let area = area.intersection(buf.area);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if buf[(x, y)].bg == Color::Reset {
                buf[(x, y)].set_bg(ground);
            }
        }
    }
}

/// a word that does something when it is clicked, and lights under the pointer. returns the
/// column after it
fn word(buf: &mut Buffer, app: &App, (x, y): (u16, u16), end: u16, words: &str, what: Hit) -> u16 {
    let area = Rect::new(x, y, cell_width(words) as u16, 1).intersection(Rect { x, y, width: end.saturating_sub(x), height: 1 });
    let lit = over(app, area);
    let style = if lit { app.theme.bold(Token::Accent) } else { app.theme.style(Token::Muted) };
    hit(app, area, what);
    paint::write(buf, x, y, end, &[Span::styled(words.to_owned(), style)])
}

/// how a button looks
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// something that can be done
    Plain,
    /// the one that is on, or the one to press next
    Lit,
    /// not now
    Idle,
}

/// a button: words on glass of their own, half a cell wider at each end, that light up under
/// the pointer. returns the column after it
fn button(buf: &mut Buffer, app: &App, (x, y): (u16, u16), words: &str, key: Key, what: Hit) -> u16 {
    let theme = &app.theme;
    let wide = cell_width(words) as u16;
    let area = Rect::new(x, y, wide + 2, 1);
    let accent = theme.color(Token::Accent);
    let warm = app.motion.to(&format!("button:{words}:{x}"), f32::from(over(app, area) && key != Key::Idle), 90.0);
    let lit = if key == Key::Lit { 1.0 } else { warm };
    let plain = theme.wash(theme.color(Token::BorderFocus), theme.color(Token::TextStrong), 0.42);
    let tint = paint::mix(plain, if key == Key::Lit { paint::mix(accent, theme.color(Token::TextStrong), warm * 0.25) } else { accent }, lit);
    let ink = match key {
        _ if lit > 0.5 => paint::legible(theme.paper(), tint, theme.color(Token::TextStrong)),
        Key::Idle => theme.color(Token::Faint),
        _ => theme.color(Token::Accent),
    };
    let mut style = Style::default().fg(ink);
    if lit > 0.5 {
        style = style.add_modifier(Modifier::BOLD);
    }
    paint::write(buf, x + 1, y, x + 1 + wide, &[Span::styled(words.to_owned(), style)]);
    app.panes.borrow_mut().push(Pane { x: x + 1, y, wide, tint, thick: 0.72 + 0.28 * lit, shape: Shape::Row });
    hit(app, area, what);
    area.right()
}

/// a bar of glass from side to side
fn bar(app: &App, area: Rect, tint: Color, thick: f32) {
    let row = |y| Pane { x: area.x, y, wide: area.width, tint, thick, shape: Shape::Flat };
    app.panes.borrow_mut().extend((area.top()..area.bottom()).map(row));
}

/// somebody's picture: their initials on their own colour, four cells by a row and a half
fn picture(buf: &mut Buffer, app: &App, (x, y): (u16, u16), jid: &str, name: &str) {
    let theme = &app.theme;
    let color = person(theme, jid);
    let letters = fit(&crate::text::initials(name), 2);
    paint::fill(buf, Rect::new(x, y, 4, 1), color);
    let style = Style::default().fg(paint::legible(theme.paper(), color, theme.color(Token::TextStrong))).bg(color).add_modifier(Modifier::BOLD);
    paint::write(buf, x + if cell_width(&letters) < 2 { 2 } else { 1 }, y, x + 4, &[Span::styled(letters, style)]);
    app.panes.borrow_mut().push(Pane { x, y: y + 1, wide: 4, tint: color, thick: 1.0, shape: Shape::Under });
}

/// words in the middle of a rectangle
fn centre(buf: &mut Buffer, area: Rect, y: u16, spans: &[Span]) {
    if y < area.y || y >= area.bottom() {
        return;
    }
    let x = area.x + area.width.saturating_sub(paint::width_of(spans) as u16) / 2;
    paint::write(buf, x, y, area.right(), spans);
}

/// draw the whole interface
pub fn draw(frame: &mut Frame, app: &App) {
    app.motion.begin();
    let area = frame.area();
    paint(frame.buffer_mut(), app, area);
    if let Some(sheet) = app.sheet.borrow_mut().as_mut() {
        app.full.set(sheet.fit(frame.buffer_mut(), &app.theme, &app.photos.borrow()));
    }
    app.motion.finish();
}

fn paint(buf: &mut Buffer, app: &App, area: Rect) {
    let theme = &app.theme;
    app.hits.borrow_mut().clear();
    app.panes.borrow_mut().clear();
    app.photos.borrow_mut().clear();
    paint::fill(buf, area, theme.color(Token::Canvas));
    app.regions.set(Regions { window: area, ..Regions::default() });
    if area.width < 24 || area.height < 9 {
        let said = ["needs at least 24x9".to_owned(), format!("this is {}x{}", area.width, area.height)];
        for (at, line) in said.iter().enumerate() {
            let token = if at == 0 { Token::Text } else { Token::Faint };
            let y = area.y + area.height.saturating_sub(2) / 2 + at as u16;
            centre(buf, area, y, &[Span::styled(line.as_str(), theme.style(token))]);
        }
        return;
    }
    let rows = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).split(area);
    if app.linking.is_some() {
        login::draw(buf, app, rows[0]);
        status::draw(buf, app, rows[1]);
        let solid = glass::solid(buf);
        // never beside a code a camera has to read
        if app.linking.as_ref().is_some_and(|link| link.qr.is_none()) {
            scene(buf, app, rows[0]);
        }
        glass::lay(buf, theme, &app.panes.borrow(), &solid);
    } else {
        main(buf, app, rows[0]);
        status::draw(buf, app, rows[1]);
        let solid = glass::solid(buf);
        scene(buf, app, area);
        glass::lay(buf, theme, &app.panes.borrow(), &solid);
        talk::notice(buf, app, app.regions.get().talk);
    }
    // the first time a screen is seen it comes up out of the paper
    paint::veil(buf, area, theme.paper(), 1.0 - app.motion.enter("dawn", 700.0));
    // a popup that opens again starts at the top of itself
    let open = app.popup.as_ref().map(popup::name);
    app.list_offsets.borrow_mut().retain(|name, _| !name.starts_with("popup:") || Some(name) == open.as_ref());
    if let Some(showing) = &app.popup {
        // the room goes quiet behind a popup, except behind the looks: there it is the room
        // that is being looked at
        if !matches!(showing.kind, crate::popup::Kind::Themes { .. }) {
            let open = app.motion.from("hush", 0.0, 1.0, 200.0);
            paint::veil(buf, area, theme.paper(), 0.5 * open);
        }
        popup::draw(buf, app, showing, area);
        talk::notice(buf, app, area);
    } else {
        // the room comes back as the box goes
        let left = app.motion.to("hush", 0.0, 140.0);
        paint::veil(buf, area, theme.paper(), 0.5 * left);
        popup::leave(buf, app, area);
    }
    // a card marks its cells so that the scene stays off them, and nobody else needs to know
    for cell in &mut buf.content {
        if cell.underline_color == Color::Indexed(0) {
            cell.underline_color = Color::Reset;
        }
        if cell.fg == Color::Indexed(0) {
            cell.fg = Color::Reset;
        }
    }
    // a terminal that will not take the paper gets it painted, or the ink could not be read
    if theme.fill {
        for cell in &mut buf.content {
            if cell.bg == Color::Reset {
                cell.bg = theme.paper();
            }
            if cell.fg == Color::Reset {
                cell.fg = theme.color(Token::Text);
            }
        }
    }
}

/// the look's scene, in whatever the screen has left empty
fn scene(buf: &mut Buffer, app: &App, area: Rect) {
    // a message that lands stirs whatever is in the scene: it goes a few times as fast for a
    // moment, and settles
    let clock = app.motion.seconds();
    let (then, stir) = (app.scene_clock.replace(clock), 1.0 - app.motion.fired("stir"));
    if !app.motion.on() || then.is_nan() {
        app.scene_at.set(if app.motion.on() { clock + app.scene_from } else { clock });
    } else if app.focused {
        let passed = (clock - then).clamp(0.0, 0.1) * (1.0 + stir * 2.5);
        app.scene_at.set((app.scene_at.get() + passed) % 3600.0);
    }
    let now = app.scene_at.get();
    // a look put on comes up out of its paper
    let shown = app.motion.enter(&format!("scene:{}", app.theme.look().name()), 1100.0);
    crate::scenery::gleam(buf, &app.theme, area, now);
    // the clock goes back to nothing once an hour, and the scene goes out for it and comes
    // back rather than jumping
    let turn = if app.motion.on() { (now / 1.5).min((3600.0 - now) / 1.5).clamp(0.0, 1.0) } else { 1.0 };
    // it goes on behind the conversation, but not behind the box or the line over it
    let page = app.regions.get().messages;
    let clock = app.motion.on().then(|| app.motion.seconds());
    app.world.borrow_mut().draw(buf, &app.theme, area, page, now, shown * turn, clock);
}

/// the client itself: the chats, and what was said in the one that is open
fn main(buf: &mut Buffer, app: &App, area: Rect) {
    let grid = grid::Grid::of(area.width, app.focus == Focus::List || app.open.is_none());
    let list = app.motion.to("chats", f32::from(grid.chats), 180.0).round() as u16;
    let chats = Rect { width: list.min(area.width), ..area };
    let talk = Rect { x: chats.right(), width: area.width - chats.width, ..area };
    app.regions.set(Regions { talk, ..app.regions.get() });
    // a pane that is only a sliver, on its way in or out, is paper until there is room in it
    if chats.width >= 20 {
        side::chats(buf, app, chats);
    }
    if talk.width >= 20 {
        conversation(buf, app, talk);
    }
}

fn conversation(buf: &mut Buffer, app: &App, area: Rect) {
    let Some(open) = &app.open else { return login::welcome(buf, app, area) };
    let column = Column::of(area.width, open.kind == joney_protocol::ChatKind::Group);
    let rows = Layout::vertical([
        Constraint::Length(grid::title(area.height)),
        Constraint::Min(3),
        Constraint::Length(1),
        // the box grows and shrinks a row at a time, and never has less than it needs to be
        // typed in
        Constraint::Length({
            let tall = write::height(app, area);
            let now = app.motion.to("strip", f32::from(tall), 120.0).ceil() as u16;
            now.max(write::least(app).min(tall))
        }),
    ])
    .split(area);
    app.regions.set(Regions { messages: rows[1], composer: rows[3], ..app.regions.get() });
    talk::messages(buf, app, open, rows[1], column);
    talk::header(buf, app, open, rows[0]);
    talk::typing(buf, app, open, rows[2], column);
    write::composer(buf, app, open, rows[3]);
}
