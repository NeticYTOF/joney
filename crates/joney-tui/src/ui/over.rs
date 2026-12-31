//! What is drawn over everything: the one popup, and the page for linking a phone.

use std::time::Instant;

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use super::{BOLD, PANE, PLAIN, Pen};
use crate::app::Hit;
use crate::color::{BLACK, Rgb, WHITE};
use crate::motion::QUICK;
use crate::popup::{ACROSS, Act, Kind, Popup};
use crate::text::{clip, dress, spans, width, wrap};
use crate::themes::{Skin, THEMES};

pub fn hints(popup: &Popup) -> &'static [(&'static str, &'static str)] {
    match popup.kind {
        Kind::Themes { .. } => &[("↑↓", "try one on"), ("Enter", "keep it"), ("Esc", "put the old one back")],
        Kind::Emoji => &[("type", "to search"), ("Enter", "choose"), ("Esc", "close")],
        Kind::Help => &[("Esc", "close")],
        Kind::Find => &[("Enter", "search, then copy"), ("Esc", "close")],
        Kind::Attach => &[("Enter", "send"), ("Esc", "close")],
        Kind::Phone => &[("Enter", "get a code"), ("Esc", "close")],
        Kind::Prompt => &[("type", "the answer"), ("Enter", "save"), ("Esc", "cancel")],
        Kind::Confirm => &[("←→", "choose"), ("Enter", "do it"), ("Esc", "cancel")],
        _ => &[("↑↓", "choose"), ("Enter", "do it"), ("Esc", "close")],
    }
}

/// Let what is behind a popup fall back.
fn dim(pen: &mut Pen, by: f32) {
    let to = pen.s.side.to(BLACK, 0.5);
    let fade = |c: Color| match c {
        Color::Rgb(r, g, b) => Rgb(r.into(), g.into(), b.into()).to(to, by).into(),
        other => other,
    };
    for cell in &mut pen.buf.content {
        (cell.fg, cell.bg) = (fade(cell.fg), fade(cell.bg));
    }
}

pub fn popup(pen: &mut Pen, body: Rect) {
    let (app, s) = (pen.app, pen.s);
    let Some(popup) = &app.popup else { return };
    let rows = popup.showing();
    let wide = match popup.kind {
        Kind::Menu => {
            let label = popup.rows.iter().map(|r| width(&r.label) + if r.detail.is_empty() { 0 } else { width(&r.detail) + 3 });
            label.max().unwrap_or(0).max(width(&popup.title)).clamp(20, 44) as u16 + 6
        }
        Kind::Emoji => ACROSS as u16 * 5 + 4,
        Kind::Themes { .. } => 34,
        Kind::Help => 64,
        _ => 54,
    }
    .min(body.width);
    let room = usize::from(wide.saturating_sub(6)).max(4);
    let across = if popup.is_grid() { ACROSS } else { 1 };
    let about = if let Kind::Themes { .. } = popup.kind { THEMES[app.theme].about } else { popup.note.as_str() };
    let note = if about.is_empty() { Vec::new() } else { wrap(&dress(about, Style::new(), Style::new()), room) };
    let field = if popup.field.is_some() { 2 } else { 0 };
    let sure = popup.kind == Kind::Confirm;
    let lines = if sure { 1 } else { rows.len().div_ceil(across) };
    // title, a gap, the note and a gap, the line to type on and a gap, and the foot
    let fixed = 4 + if note.is_empty() { 0 } else { note.len() as u16 + 1 } + field;
    let most = usize::from(body.height.saturating_sub(fixed + 1)).max(1);
    // a list keeps its size while it is searched
    let full = if sure { 1 } else { popup.rows.len().div_ceil(across) };
    let shown = full.max(usize::from(!popup.is_grid() && popup.kind == Kind::Contacts)).min(most).min(if popup.kind == Kind::Help { 40 } else { 22 });
    let tall = (fixed + shown as u16).min(body.height);

    let arrived = app.motion.spring(&format!("popup:{}", popup.title), 0.0, 1.0, QUICK);
    let area = match (&popup.kind, popup.near) {
        // the list of themes sits to the side, so the theme can be seen
        (Kind::Themes { .. }, _) => Rect::new(body.x + 1, body.y + body.height.saturating_sub(tall) / 2, wide, tall),
        (_, Some((x, y))) => Rect::new(
            x.min(body.right().saturating_sub(wide)).max(body.x),
            y.min(body.bottom().saturating_sub(tall)).max(body.y),
            wide,
            tall,
        ),
        _ => Rect::new(body.x + (body.width - wide) / 2, body.y + body.height.saturating_sub(tall) / 2, wide, tall),
    };
    if !matches!(popup.kind, Kind::Themes { .. }) {
        dim(pen, 0.55 * arrived);
    }
    // it opens from the middle
    let open = ((f32::from(tall) * arrived.max(0.2)).round() as u16).clamp(1, tall);
    if open < tall {
        pen.panel(Rect { y: area.y + (tall - open) / 2, height: open, ..area }, s.panel);
        return;
    }
    let inner = pen.panel(area, s.panel);
    pen.hit(area, Hit::Popup);
    let x = inner.x + 2;
    let mut y = inner.y + 1;
    pen.put(x, y, room, &clip(&popup.heading(), room), s.accent, BOLD);
    y += 2;
    for line in &note {
        let mut at = x;
        for span in spans(line) {
            at = pen.put(at, y, room, &span.content, s.dim, PLAIN);
        }
        y += 1;
    }
    y += u16::from(!note.is_empty());
    if let Some(field) = &popup.field {
        let spot = pen.panel(Rect::new(x - 1, y, room as u16 + 2, 1), s.theirs);
        let keep = room.saturating_sub(3);
        let before = width(&field.text[..field.at]);
        let skip = before.saturating_sub(keep);
        if field.text.is_empty() {
            pen.put(spot.x + 1, y, keep, popup.placeholder, s.dim, PLAIN);
        }
        let mut lost = 0;
        let text: String = field.text.chars().skip_while(|c| {
            lost += width(c.encode_utf8(&mut [0; 4]));
            lost <= skip
        }).collect();
        pen.put(spot.x + 1, y, keep + 1, &text, s.text, PLAIN);
        pen.cursor = Some((spot.x + 1 + (before - skip) as u16, y));
        y += 2;
    }
    if sure {
        let mut at = x;
        for (i, row) in rows.iter().enumerate() {
            let words = format!("  {}  ", row.label);
            let spot = Rect::new(at, y, width(&words) as u16 + 2, 1);
            let (ink, ground) = match (popup.at == i || pen.over(spot), row.grave) {
                (true, true) => (if s.bad.against(BLACK) > s.bad.against(WHITE) { BLACK } else { WHITE }, s.bad),
                (true, false) => (s.on_accent, s.accent),
                (false, true) => (s.bad, s.theirs),
                (false, false) => (s.text, s.theirs),
            };
            pen.pill(at, y, &words, ink, ground, BOLD);
            pen.hit(spot, Hit::PopupRow(i));
            at = spot.right() + 1;
        }
        return;
    }
    if rows.is_empty() && popup.field.is_some() && !popup.rows.is_empty() {
        pen.put(x, y, room, "Nothing matches that.", s.dim, PLAIN);
        return;
    }
    let line = popup.at / across;
    let top = line.saturating_sub(shown / 2).min(lines.saturating_sub(shown));
    for (i, row) in rows.iter().enumerate().skip(top * across).take(shown * across) {
        let down = y + (i / across - top) as u16;
        if popup.is_grid() {
            let spot = Rect::new(x - 1 + (i % across) as u16 * 5, down, 5, 1);
            if popup.at == i || pen.over(spot) {
                pen.pill(spot.x, down, &format!("{} ", row.label), s.text, s.select, PLAIN);
            } else {
                pen.put(spot.x + 1, down, 2, &row.label, s.text, PLAIN);
            }
            pen.hit(spot, Hit::PopupRow(i));
            continue;
        }
        let spot = Rect::new(inner.x, down, inner.width, 1);
        if row.heading {
            // a heading names the rows under it: it takes no hover, no cursor
            // and no click, because there is nothing to choose
            let aside = width(&row.detail).min(room / 2);
            let left = room - aside - usize::from(aside > 0) * 2;
            pen.put(x, down, left, &clip(&row.label, left), s.accent, BOLD);
            if aside > 0 {
                pen.put(x + (room - aside) as u16, down, aside, &clip(&row.detail, aside), s.dim, PLAIN);
            }
            continue;
        }
        let chosen = popup.at == i && popup.kind != Kind::Help;
        if chosen || (pen.over(spot) && popup.kind != Kind::Help) {
            pen.fill(spot, if chosen { s.select } else { s.hover });
        }
        if chosen {
            pen.mark(inner.x, down, "▌", s.accent);
        }
        let ink = if row.grave { s.bad.readable_on(&[s.select, s.panel], 4.5) } else { s.text };
        match (&popup.kind, &row.act) {
            (Kind::Help, _) => {
                pen.put(x, down, 16, &row.detail, s.accent, PLAIN);
                pen.put(x + 17, down, room.saturating_sub(17), &row.label, s.text, PLAIN);
            }
            (Kind::Themes { .. }, Act::Theme(at)) => {
                let theirs = Skin::of(&THEMES[*at]);
                for (k, color) in [theirs.paper, theirs.mine, theirs.paints[0], theirs.accent].into_iter().enumerate() {
                    pen.fill(Rect::new(x + k as u16 * 2, down, 2, 1), color);
                }
                pen.put(x + 10, down, 12, &row.label, ink, PLAIN);
                let kind = if THEMES[*at].light { "light" } else { "dark" };
                pen.put(x + (room - width(kind)) as u16, down, 5, kind, s.dim, PLAIN);
            }
            _ => {
                let aside = width(&row.detail).min(room / 2);
                let left = room - aside - usize::from(aside > 0) * 2;
                pen.put(x, down, left, &clip(&row.label, left), ink, PLAIN);
                pen.put(x + (room - aside) as u16, down, aside, &clip(&row.detail, aside), s.dim, PLAIN);
            }
        }
        if popup.kind != Kind::Help {
            pen.hit(spot, Hit::PopupRow(i));
        }
    }
    // there is more than fits
    if lines > shown {
        let at = y + (top * shown.saturating_sub(1) / (lines - shown)) as u16;
        pen.mark(inner.right() - 1, at, "▐", s.accent);
    }
}

pub fn linking(pen: &mut Pen, area: Rect) {
    let (app, s) = (pen.app, pen.s);
    let Some(link) = &app.linking else { return };
    let wide = 36.min(area.width.saturating_sub(6));
    let side = link.qr.as_ref().filter(|_| link.problem.is_none()).map_or(0, |q| q.side as u16 + 4);
    let fits = side > 0 && area.width >= wide + side + 12 && side.div_ceil(2) <= area.height;
    // the steps in the middle, with the code beside them once there is one
    let all = wide + if fits { side + 6 } else { 0 };
    let steps = Rect::new(area.x + (area.width - all) / 2, area.y, wide, area.height);
    let tall = 18.min(area.height);
    let card = Rect::new(steps.x - 3, area.y + (area.height - tall) / 2, wide + 6, tall);
    app.words.borrow_mut().push(card);
    pen.pane(card, s.side, PANE);

    let mut y = area.y + area.height.saturating_sub(15) / 2;
    let line = |pen: &mut Pen, y: &mut u16, words: &str, ink: Rgb, how| {
        for row in wrap(&dress(words, Style::new(), Style::new()), steps.width.into()) {
            let words: String = row.into_iter().map(|g| g.0).collect();
            pen.put(steps.x, *y, steps.width.into(), &words, ink, how);
            *y += 1;
        }
    };
    line(pen, &mut y, "Link joney to your phone", s.accent, BOLD);
    y += 1;
    if let Some((code, phone)) = &link.code {
        line(pen, &mut y, "1. Open WhatsApp on your phone", s.text, PLAIN);
        line(pen, &mut y, "2. Go to Settings, then Linked devices", s.text, PLAIN);
        line(pen, &mut y, "3. Tap Link a device, then Link with phone number instead", s.text, PLAIN);
        line(pen, &mut y, &format!("4. Type this code (for +{phone})"), s.text, PLAIN);
        y += 1;
        pen.pill(steps.x, y, &format!("  {code}  "), s.on_accent, s.accent, BOLD);
        return;
    }
    line(pen, &mut y, "1. Open WhatsApp on your phone", s.text, PLAIN);
    line(pen, &mut y, "2. Go to Settings, then Linked devices", s.text, PLAIN);
    line(pen, &mut y, "3. Tap Link a device, and point your phone at the code", s.text, PLAIN);
    y += 1;
    if let Some(problem) = &link.problem {
        line(pen, &mut y, problem, s.bad, PLAIN);
        y += 1;
        pen.button(steps.x, y, " Try again ", s.panel, Act::Link);
        y += 2;
    } else if link.qr.is_none() {
        line(pen, &mut y, "Getting a code…", s.dim, PLAIN);
        y += 1;
    } else if !fits {
        line(pen, &mut y, "This window is too small for the code. Make it bigger, or use your phone number.", s.warn, PLAIN);
        y += 1;
    } else if let Some(until) = link.until {
        let left = until.saturating_duration_since(Instant::now()).as_secs();
        line(pen, &mut y, &format!("A new code comes in {left} seconds"), s.dim, PLAIN);
        y += 1;
    }
    pen.button(steps.x, y, " Use my phone number instead ", s.panel, Act::LinkByPhone);

    let Some(qr) = link.qr.as_ref().filter(|_| fits) else { return };
    let left = steps.right() + 6;
    let top = area.y + (area.height - side.div_ceil(2)) / 2;
    // black on white whatever the theme: phones do not all read it the other way
    let at = |x: u16, y: u16| {
        let dark = x >= 2 && y >= 2 && qr.dark(usize::from(x) - 2, usize::from(y) - 2);
        Color::from(if dark { BLACK } else { WHITE })
    };
    for row in 0..side.div_ceil(2) {
        for x in 0..side {
            let cell = &mut pen.buf[(left + x, top + row)];
            cell.reset();
            cell.set_symbol("▀").set_fg(at(x, row * 2)).set_bg(at(x, row * 2 + 1));
        }
    }
}
