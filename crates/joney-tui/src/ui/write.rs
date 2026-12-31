//! The box you type in. The frame is janem's, and in it is what WhatsApp Web has there: a file
//! and an emoji on the left, the words, and send on the right.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::{Key, button, fit, hit, word};
use crate::app::{App, Focus, Hit, OpenChat, gist};
use crate::paint;
use crate::popup::Act;
use crate::theme::{Theme, Token};

/// the cell the next letter lands in
pub(super) fn cursor(theme: &Theme) -> Style {
    Style::default().bg(theme.color(Token::Accent)).fg(theme.paper())
}

/// how much of the box the buttons take on the left, and on the right
const LEFT: u16 = 10;
const RIGHT: u16 = 11;

fn room(area: Rect) -> usize {
    usize::from(area.width.saturating_sub(LEFT + RIGHT)).max(4)
}

/// how many rows the box takes, which is what is typed in it and no more than ten
pub(super) fn height(app: &App, area: Rect) -> u16 {
    let lines = app.composer.rows(room(area)).0.len();
    (lines.max(1) + usize::from(banner(app).is_some()) + 2).clamp(3, 10) as u16
}

/// the rows the box cannot do without: its edges, one line, and what it says over them
pub(super) fn least(app: &App) -> u16 {
    3 + u16::from(banner(app).is_some())
}

/// what the box is doing, when it is doing more than sending: that, and the words it is about
fn banner(app: &App) -> Option<(String, String)> {
    let id = app.editing.as_ref().or(app.replying.as_ref())?;
    let message = app.message(id);
    let what = match message {
        _ if app.editing.is_some() => "Editing".to_owned(),
        Some(m) if m.from_me => "Replying to yourself".to_owned(),
        Some(m) if !m.sender_name.is_empty() => format!("Replying to {}", fit(&m.sender_name, 20)),
        _ => format!("Replying to {}", fit(app.open.as_ref().map_or("", |open| &open.name), 20)),
    };
    Some((what, joney_protocol::one_line(&message.map(gist).unwrap_or_default(), 160)))
}

/// the box
pub(super) fn composer(buf: &mut Buffer, app: &App, open: &OpenChat, area: Rect) {
    let theme = &app.theme;
    let typing = app.focus == Focus::Write;
    let awake = app.motion.to("box", f32::from(typing), 140.0);
    let edge = paint::mix(theme.color(Token::BorderFocus), theme.color(Token::Accent), awake);
    let mut field = area;
    let from = area.x + 2;
    // the line above the box says what enter will do, so nothing is a surprise
    if let Some((what, words)) = banner(app) {
        let close = area.right().saturating_sub(10);
        let end = paint::write(buf, from, field.y, close, &[Span::styled(what, theme.bold(Token::Accent))]);
        let left = usize::from(close.saturating_sub(end + 3));
        paint::write(buf, end + 2, field.y, close, &[Span::styled(fit(&words, left), theme.style(Token::Faint))]);
        word(buf, app, (close, field.y), area.right(), "\u{00d7} Cancel", Hit::CancelReply);
        field = Rect { y: field.y + 1, height: field.height.saturating_sub(1), ..field };
    }
    if !app.can_write() {
        let words = [Span::styled("You can read this, but not write in it", theme.style(Token::Faint).add_modifier(Modifier::ITALIC))];
        paint::outline(buf, theme, field, theme.color(Token::Border));
        paint::write(buf, from, field.y + 1, area.right(), &words);
        return;
    }
    paint::frame(buf, theme, field, edge);
    hit(app, field, Hit::Write);
    // what was in it has gone, and a light goes along the edge it left by
    let sent = app.motion.fired("sent");
    if sent < 1.0 && field.width > 4 {
        let at = field.x as f32 + sent * field.width as f32;
        let reach = field.width as f32 / 6.0;
        for x in field.left()..field.right() {
            let near = (1.0 - (x as f32 - at).abs() / reach).max(0.0);
            let cell = &mut buf[(x, field.y)];
            cell.set_fg(paint::mix(cell.fg, theme.color(Token::TextStrong), near * (1.0 - sent * sent)));
        }
    }
    keys(buf, app, field);
    let input = Rect { x: area.x + LEFT, y: field.y + 1, width: room(area) as u16, height: field.height.saturating_sub(2) };
    if input.height == 0 {
        return;
    }
    if app.composer.text.is_empty() {
        let words = format!("Write to {}", open.name);
        let from = if typing {
            buf[(input.x, input.y)].set_style(cursor(theme));
            input.x + 1
        } else {
            input.x
        };
        let style = theme.style(Token::Faint).add_modifier(Modifier::ITALIC);
        paint::write(buf, from, input.y, input.right(), &[Span::styled(fit(&words, input.width as usize - 1), style)]);
        return;
    }
    let (rows, (row, at)) = app.composer.rows(room(area));
    // the box stops growing at ten rows, and then scrolls to keep the cursor in it
    let height = input.height as usize;
    let offset = if rows.len() > height { (row + 1).saturating_sub(height).min(rows.len() - height) } else { 0 };
    for (index, text) in rows.iter().enumerate().skip(offset).take(height) {
        let y = input.y + (index - offset) as u16;
        paint::write(buf, input.x, y, input.right() + 1, &[Span::styled(text.as_str(), theme.style(Token::Text))]);
        if index == row && typing {
            buf[(input.x + at as u16, y)].set_style(cursor(theme));
        }
    }
}

/// what there is to click, on the last row in the box
fn keys(buf: &mut Buffer, app: &App, field: Rect) {
    if field.height < 3 {
        return;
    }
    let y = field.bottom() - 2;
    let at = button(buf, app, (field.x + 1, y), "+", Key::Plain, Hit::Do(Act::Attach));
    button(buf, app, (at + 1, y), "\u{263a}", Key::Plain, Hit::Do(Act::EmojiMenu(None)));
    let key = if app.composer.text.trim().is_empty() { Key::Idle } else { Key::Lit };
    let words = if app.editing.is_some() { " Save " } else { " Send " };
    button(buf, app, (field.right() - 9, y), words, key, Hit::Send);
}
