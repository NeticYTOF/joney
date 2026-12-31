//! The box you write in, and the line over it that says what you are answering.

use ratatui::layout::Rect;

use super::{AIRY, BOLD, PANE, PLAIN, Pen};
use crate::app::{App, Focus, Hit, gist};
use crate::popup::Act;
use crate::text::{clip, width};

const TALLEST: usize = 6;
const SEND: &str = " Send ";

/// The cells either side of the box: the buttons on the left and the one on the right.
const LEFT: u16 = 9;
const RIGHT: u16 = 10;

fn room(area: Rect) -> usize {
    usize::from(area.width.saturating_sub(LEFT + RIGHT + 4)).max(4)
}

pub fn height(app: &App, area: Rect) -> u16 {
    let air = if area.height >= AIRY { 2 } else { 0 };
    // a poll is one line at a time, whatever the draft would take
    if app.poll.is_some() {
        return 1 + air;
    }
    let bar = u16::from(app.replying.is_some() || app.editing.is_some());
    app.composer.rows(room(area)).0.len().min(TALLEST) as u16 + air + bar
}

pub fn draw(pen: &mut Pen, area: Rect) {
    let (app, s) = (pen.app, pen.s);
    pen.glass(area, s.panel, PANE);
    let bar = app.replying.as_ref().or(app.editing.as_ref());
    let mut y = area.y;
    if let Some(id) = bar {
        let message = app.message(id);
        let what = match message {
            _ if app.editing.is_some() => "Editing ".to_owned(),
            Some(m) if m.from_me => "Replying to yourself ".into(),
            Some(m) if !m.sender_name.is_empty() => format!("Replying to {} ", m.sender_name),
            _ => format!("Replying to {} ", app.open.as_ref().map_or("", |o| &o.name)),
        };
        let line = Rect { y, height: 1, ..area };
        pen.glass(line, s.panel.to(s.accent, 0.2), 0.5);
        pen.mark(area.x + 1, y, "▌", s.accent);
        let stop = area.right().saturating_sub(5);
        let x = pen.put(area.x + 3, y, stop.saturating_sub(area.x + 4).into(), &what, s.accent, BOLD);
        let left = usize::from(stop.saturating_sub(x + 1));
        pen.put(x, y, left, &clip(&message.map(gist).unwrap_or_default().replace('\n', " "), left), s.dim, PLAIN);
        let close = Rect::new(stop, y, 3, 1);
        let ink = if pen.over(close) { s.bad } else { s.dim };
        pen.put(stop + 1, y, 1, "×", ink, BOLD);
        pen.hit(close, Hit::CancelReply);
        y += 1;
    }
    let airy = area.height >= y - area.y + 3;
    if airy {
        y += 1;
    }
    if !app.can_write() {
        pen.put(area.x + 2, y, area.width.into(), "You can read this, but not write in it.", s.dim, PLAIN);
        return;
    }
    // the poll composer takes the box while it is up: its own line, and enter
    // moves to the next step instead of sending what is typed
    if let Some(poll) = &app.poll {
        let room = room(area);
        let field = Rect::new(area.x + LEFT, y, room as u16 + 4, 1);
        let inner = pen.panel(field, s.theirs);
        pen.hit(field, Hit::Write);
        let line = poll.line();
        pen.put(inner.x + 1, y, room, &clip(&line, room), s.text, PLAIN);
        if app.focus == Focus::Write {
            pen.cursor = Some((inner.x + 1 + width(&line).min(room) as u16, y));
        }
        return;
    }
    let room = room(area);
    let (rows, (row, column)) = app.composer.rows(room);
    let shown = rows.len().min(TALLEST);
    let top = (row + 1).saturating_sub(shown);
    let last = y + shown as u16 - 1;

    let attach = pen.button(area.x + 1, last, "+", s.panel, Act::Attach);
    pen.button(attach.right() + 1, last, "☺", s.panel, Act::EmojiMenu(None));

    let field = Rect::new(area.x + LEFT, y, room as u16 + 4, shown as u16);
    let inner = pen.panel(field, s.theirs);
    pen.hit(field, Hit::Write);
    if app.composer.text.is_empty() {
        // a box that takes nothing says why, rather than looking broken
        let words = if app.may_not_post() { "Only admins can post here" } else { "Write a message" };
        pen.put(inner.x + 1, y, room, words, s.dim, PLAIN);
    }
    for (i, line) in rows.iter().skip(top).take(shown).enumerate() {
        pen.put(inner.x + 1, y + i as u16, room, line, s.text, PLAIN);
    }
    // a light runs along the box after what was sent
    let left = app.motion.knocked("sent");
    if left > 0.02 {
        let head = (1.0 - left) * f32::from(inner.width + 12);
        for i in 0..inner.width {
            let behind = head - f32::from(i);
            if (0.0..12.0).contains(&behind) {
                let color = s.theirs.to(s.accent, (1.0 - behind / 12.0) * 0.7);
                (y..=last).for_each(|y| {
                    pen.buf[(inner.x + i, y)].set_bg(color.into());
                });
            }
        }
    }
    if app.focus == Focus::Write {
        pen.cursor = Some((inner.x + 1 + column as u16, y + (row - top) as u16));
    }

    let ready = !app.composer.text.trim().is_empty();
    let send = Rect::new(field.right(), last, width(SEND) as u16 + 2, 1);
    let words = if app.editing.is_some() { " Save " } else { SEND };
    if ready {
        let ground = if pen.over(send) { s.accent.to(s.text, 0.2) } else { s.accent };
        pen.pill(send.x, last, words, s.on_accent, ground, BOLD);
    } else {
        pen.pill(send.x, last, words, s.dim, s.panel, PLAIN);
    }
    pen.hit(send, Hit::Send);
}
