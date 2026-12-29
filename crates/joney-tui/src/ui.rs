//! Drawing. One frame, four regions, one accent.
//!
//! The palette and glyphs are the spec's (`docs/ui-spec.md` 4.2 and 4.3). This
//! module is the honest first pass: the frame, the list, the thread and the
//! composer. Overlays, pickers and the info pane are not here yet, and nothing
//! in this file draws a placeholder for them.
//!
//! Wrapping is done per frame for the messages on screen. The spec's line index
//! (section 9.1) arrives with the scrolling work; at 50 messages a window the
//! difference is not measurable, and pretending to have the index would be a
//! lie in the memory budget.

use joney_protocol::{Ack, ChatKind, MediaState, Message, MessageKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use crate::app::{App, Focus, ack_glyph, chat_glyph, chat_time, message_time};

/// The palette: truecolor with the spec's values. Terminals that cannot do
/// truecolor still get a readable frame because the fallbacks are all greys.
pub mod palette {
    use ratatui::style::Color;

    pub const GROUND: Color = Color::Rgb(0x0b, 0x0b, 0x0c);
    pub const PANEL: Color = Color::Rgb(0x12, 0x12, 0x14);
    pub const RAISED: Color = Color::Rgb(0x1a, 0x1a, 0x1d);
    pub const LINE: Color = Color::Rgb(0x2a, 0x2a, 0x2e);
    pub const TEXT: Color = Color::Rgb(0xe6, 0xe6, 0xe6);
    pub const DIM: Color = Color::Rgb(0x8a, 0x8a, 0x90);
    pub const FAINT: Color = Color::Rgb(0x5a, 0x5a, 0x60);
    pub const ACCENT: Color = Color::Rgb(0xff, 0x8a, 0x3d);
    pub const ACCENT_DIM: Color = Color::Rgb(0xa3, 0x55, 0x2a);
    pub const DANGER: Color = Color::Rgb(0xff, 0x5c, 0x5c);
    pub const WARN: Color = Color::Rgb(0xf2, 0xc1, 0x4e);
    pub const OK: Color = Color::Rgb(0x57, 0xc9, 0x8a);
    pub const BUBBLE_SELF: Color = Color::Rgb(0x16, 0x16, 0x1a);
}

/// Draw one frame.
pub fn draw(frame: &mut Frame<'_>, app: &App) {
    let area = frame.area();
    if area.width < 64 || area.height < 16 {
        let msg = format!(
            "Joney needs at least 64x16. Now {}x{}.",
            area.width, area.height
        );
        frame.render_widget(
            Paragraph::new(msg)
                .style(Style::default().fg(palette::WARN).bg(palette::GROUND))
                .alignment(ratatui::layout::Alignment::Center),
            area,
        );
        return;
    }

    // Pairing owns the frame until a device is linked: there is nothing
    // behind it that a person can use.
    if let Some(pairing) = &app.pairing {
        crate::pairing::draw(frame, pairing);
        return;
    }

    // Two things can sit above the panes: a call being offered, and whatever the
    // connection is doing. The call goes first because it is the one with a
    // clock on it.
    // Each notice is one row, so a line longer than the frame is cut where it
    // ends rather than running past the edge and being clipped there.
    let notice_room = area.width.saturating_sub(1) as usize;
    let mut notices: Vec<Line<'static>> = Vec::new();
    if let Some(call) = &app.call {
        notices.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                truncate(&call.line(), notice_room),
                Style::default().fg(palette::ACCENT),
            ),
        ]));
    }
    if let Some(banner) = &app.banner {
        notices.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                truncate(banner, notice_room),
                Style::default().fg(palette::WARN),
            ),
        ]));
    }
    let banner_rows = notices.len() as u16;
    // Toasts sit above the status row, one row each, and they are counted out of
    // the panes' room rather than over it: the panes keep at least three rows,
    // so a screen with three toasts still has a list, a thread and a composer.
    let toast_rows = app.toasts.len().min(crate::app::TOAST_LIMIT) as u16;
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(3),
            Constraint::Length(banner_rows),
            Constraint::Length(toast_rows),
            Constraint::Length(1),
        ])
        .split(area);

    if !notices.is_empty() {
        frame.render_widget(
            Paragraph::new(notices).style(Style::default().bg(palette::GROUND)),
            rows[1],
        );
    }

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(5),
            Constraint::Length(32),
            Constraint::Length(1),
            Constraint::Min(34),
        ])
        .split(rows[0]);

    draw_rail(frame, app, cols[0]);
    draw_list(frame, app, cols[1]);
    // One blank column of ground between panes, per the spec: a gutter, not a
    // border.
    frame.render_widget(
        Block::default().style(Style::default().bg(palette::GROUND)),
        cols[2],
    );
    draw_thread(frame, app, cols[3]);
    if toast_rows > 0 {
        draw_toasts(frame, app, rows[2]);
    }
    draw_status(frame, app, rows[3]);

    // The picker and the search box, then the overlay: the overlay is the most
    // modal of the three, and all of them sit on the frame already laid out.
    if let Some(settings) = &app.settings {
        settings.draw(frame.buffer_mut(), area);
    }
    if let Some(diagnostics) = &app.diagnostics {
        diagnostics.draw(frame.buffer_mut(), area);
    }
    if let Some(picker) = &app.label_picker {
        picker.draw(frame.buffer_mut(), area);
    }
    if let Some(info) = &app.info {
        info.draw(frame.buffer_mut(), area);
    }
    if let Some(starred) = &app.starred {
        starred.draw(frame.buffer_mut(), area);
    }
    if let Some(forward) = &app.forward {
        forward.draw(frame.buffer_mut(), area);
    }
    if let Some(actions) = &app.actions {
        actions.draw(frame.buffer_mut(), area);
    }
    if let Some(picker) = &app.disappearing {
        picker.draw(frame.buffer_mut(), area);
    }
    if let Some(picker) = &app.react {
        picker.draw(frame.buffer_mut(), area);
    }
    if let Some(picker) = &app.poll {
        picker.draw(frame.buffer_mut(), area);
    }
    if let Some(group) = &app.group {
        group.draw(frame.buffer_mut(), area);
    }
    if let Some(channel) = &app.channel {
        channel.draw(frame.buffer_mut(), area);
    }
    if let Some(list) = &app.channels {
        list.draw(frame.buffer_mut(), area);
    }
    if let Some(composer) = &app.status_composer {
        composer.draw(frame.buffer_mut(), area);
    }
    if let Some(jump) = &app.jump {
        jump.draw(frame.buffer_mut(), area);
    }
    if let Some(create) = &app.group_create {
        create.draw(frame.buffer_mut(), area);
    }
    if let Some(blocked) = &app.blocked {
        blocked.draw(frame.buffer_mut(), area);
    }
    if let Some(picker) = &app.picker {
        picker.draw(frame.buffer_mut(), area);
    }

    if let Some(search) = &app.search {
        search.draw(frame.buffer_mut(), area);
    }

    // Overlays are last, so nothing can draw over them, and the frame they sit
    // on is the one that was already laid out.
    if let Some(overlay) = &app.overlay {
        overlay.draw(frame.buffer_mut(), area);
    }
}

fn draw_rail(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let block = Block::default().style(Style::default().bg(palette::GROUND));
    frame.render_widget(block, area);
    let items = ["●", "▸", "#", "☎", "⚙"];
    let active = 0usize;
    let mut lines: Vec<Line> = Vec::new();
    for (i, glyph) in items.iter().enumerate() {
        let style = if i == active {
            Style::default().fg(palette::ACCENT)
        } else {
            Style::default().fg(palette::FAINT)
        };
        lines.push(Line::from(Span::styled(format!("  {glyph}"), style)));
        lines.push(Line::from(""));
    }
    if let Some(account) = app.accounts.first() {
        let initial = account
            .display_name
            .chars()
            .next()
            .or_else(|| account.phone.chars().next())
            .unwrap_or('?');
        lines.push(Line::from(Span::styled(
            format!("  {initial}"),
            Style::default().fg(palette::DIM),
        )));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_list(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let focused = app.focus == Focus::List;
    let mut lines: Vec<Line> = Vec::new();
    let now = chrono::Utc::now().timestamp_millis();

    let visible = app.visible_chats();
    if visible.is_empty() {
        // Centred in the pane, per the spec's empty-state rule, and with the
        // one hint that fixes it.
        let pad = area.height.saturating_sub(2) / 2;
        for _ in 0..pad {
            lines.push(Line::from(""));
        }
        // A filtered list that is empty is not an account with no chats, and
        // saying so is the difference between "nothing here" and "nothing at
        // all".
        let (title, hint) = match app.label_name() {
            Some(name) => (format!("nothing in {name}"), "Ctrl-B for every chat".to_string()),
            None => ("no chats yet".to_string(), "Ctrl-N to start one".to_string()),
        };
        lines.push(Line::from(Span::styled(
            centre(&title, area.width),
            Style::default().fg(palette::DIM),
        )));
        lines.push(Line::from(Span::styled(
            centre(&hint, area.width),
            Style::default().fg(palette::FAINT),
        )));
    }

    // Each chat is two rows: its name and the line under it. The pane is only as
    // tall as the frame allows, so the list is a window that follows the cursor.
    // It drew every chat from the top, which meant that with more chats than the
    // pane holds the cursor walked below the bottom of the list: the highlight
    // vanished and the arrows seemed to do nothing.
    // A window whose top row is a chat gives no sign that there are chats above
    // it, and one whose last row is a chat reads as the end of the list. Each
    // note costs one of the pane's rows, so the page is shrunk until the notes
    // and the chats fit between them: a page that ignored them pushed the last
    // chat's preview off the bottom, which is the clipping this window was built
    // to avoid.
    let rows = area.height as usize;
    let total = visible.len();
    let mut page = (rows / 2).max(1);
    let (start, above, below) = loop {
        let start = if app.selected < page {
            0
        } else {
            app.selected + 1 - page
        };
        let above = start > 0;
        let below = start + page < total;
        if usize::from(above) + usize::from(below) + page * 2 <= rows || page == 1 {
            break (start, above, below);
        }
        page -= 1;
    };
    if above {
        lines.push(Line::from(Span::styled(
            "  more chats above",
            Style::default().fg(palette::FAINT),
        )));
    }
    // One width for the time column on the whole page, and the name padded to the
    // room the row sets aside for it: measured per row, "Yesterday" sat a column
    // further left than the clock above it and the list looked hand-typed.
    let when_room = visible
        .iter()
        .skip(start)
        .take(page)
        .map(|chat| chat_time(chat.last_message_at, now).chars().count())
        .max()
        .unwrap_or(0)
        .max(8);
    for (i, chat) in visible.into_iter().enumerate().skip(start).take(page) {
        let selected = i == app.selected;
        let base = if selected {
            Style::default().bg(palette::RAISED).fg(palette::TEXT)
        } else {
            Style::default().bg(palette::PANEL).fg(palette::TEXT)
        };
        let name_style = if selected && focused {
            base.fg(palette::ACCENT)
        } else {
            base
        };
        let mut top = vec![Span::styled(
            format!(" {} ", chat_glyph(chat.kind)),
            base.fg(if chat.unread { palette::ACCENT } else { palette::FAINT }),
        )];
        // The row's parts share one line, so the name is measured against what
        // is left of the panel after the glyph and the time rather than against
        // a fixed count: a narrow panel would otherwise push the time off the
        // row, and a wide one would cut a name for no reason.
        let when = chat_time(chat.last_message_at, now);
        let name_room = (area.width as usize)
            .saturating_sub(3 + 1 + when_room + 1)
            .max(6);
        top.push(Span::styled(
            format!(
                "{:<width$}",
                truncate(&chat.name, name_room),
                width = name_room
            ),
            name_style,
        ));
        top.push(Span::raw(" "));
        top.push(Span::styled(
            format!("{when:>when_room$}"),
            base.fg(palette::DIM),
        ));
        lines.push(Line::from(top));

        // A muted chat says so, and its badge is grey rather than the accent:
        // the count is still true, it just does not ask for attention. A mute
        // that has run out is not a mute, so the mark is drawn only while it
        // still holds.
        let muted = chat.muted_until.is_some_and(|until| until > now);
        let mark_room = if muted { 6 } else { 0 };
        let mut bottom = vec![Span::raw("   ")];
        // A chat with words waiting in its box says so, the way WhatsApp Web
        // does: the newest message is not what pressing enter there would do.
        let preview = match chat.draft.as_deref() {
            Some(draft) if !draft.trim().is_empty() => {
                format!("Draft: {}", draft.replace('\n', " "))
            }
            // A row whose last line the daemon has not sent yet has no preview,
            // and an empty line under a name reads as an empty conversation. The
            // protocol keeps this apart from a chat that really is empty, so the
            // words say which one this is.
            _ => chat
                .preview
                .clone()
                .unwrap_or_else(|| String::from("no preview yet")),
        };
        let badge_room = if chat.unread { 4 } else { 0 };
        let preview_room = (area.width as usize)
            .saturating_sub(3 + badge_room + mark_room)
            .max(6);
        bottom.push(Span::styled(
            truncate(&preview, preview_room),
            base.fg(palette::DIM),
        ));
        if chat.unread {
            // The badge has four columns and a count can be any size: past a
            // thousand it says 999+ rather than widening itself and pushing the
            // time off the row.
            let badge = match chat.unread_count {
                Some(n) if n > 999 => String::from("999+"),
                Some(n) if n > 0 => n.to_string(),
                _ => "•".to_string(),
            };
            bottom.push(Span::raw(" "));
            bottom.push(Span::styled(
                badge,
                base.fg(if muted { palette::DIM } else { palette::ACCENT }),
            ));
        }
        if muted {
            bottom.push(Span::styled(" muted", base.fg(palette::FAINT)));
        }
        lines.push(Line::from(bottom));
    }
    if below {
        lines.push(Line::from(Span::styled(
            "  more chats below",
            Style::default().fg(palette::FAINT),
        )));
    }

    let block = Block::default().style(Style::default().bg(palette::PANEL));
    frame.render_widget(block, area);
    let inner = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: area.height,
    };
    frame.render_widget(Paragraph::new(lines), inner);
}

/// A count with the right word after it: "1 answer", "3 answers". A line that
/// says "answer(s)" is a line nobody wrote for a person to read.
pub fn counted(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// A jid with its server part taken off: "9199...@s.whatsapp.net" becomes the
/// number, and a group or a channel keeps its own id. A wire address is not
/// something a person should read on screen.
pub fn bare_jid(jid: &str) -> String {
    let user = jid.split('@').next().unwrap_or(jid);
    let host = jid.split('@').nth(1).unwrap_or("");
    if user.is_empty() {
        return String::from(jid);
    }
    // A phone jid is a number and reads with its plus, which is the rule the
    // daemon's own fallback already uses for a chat it was not given a name
    // for. A group or a channel keeps its id.
    if host.starts_with("s.whatsapp.net") || host == "c.us" {
        return format!("+{user}");
    }
    String::from(user)
}

/// What one message says on the rows under its name: the kind of thing it is,
/// then the words it came with when it has any.
///
/// This is a function rather than a block inside the row builder so a test can
/// read the words themselves: a row that ends in a space cannot be seen in a
/// drawn frame, because the padding after it looks exactly the same.
pub fn body_text(message: &Message) -> String {
    // What a media row says: the kind of thing it is, then the words it came
    // with when it has any.
    fn with_words(what: &str, words: Option<&str>) -> String {
        match words.map(str::trim).filter(|words| !words.is_empty()) {
            Some(words) => format!("{what} {words}"),
            None => String::from(what),
        }
    }

    match message.kind {
        MessageKind::Text => message.text.clone().unwrap_or_default(),
        MessageKind::Revoked => "this message was deleted".to_string(),
        MessageKind::Image => with_words("[photo]", message.text.as_deref()),
        MessageKind::Video => with_words("[video]", message.text.as_deref()),
        // A gif can carry words like any other media, and they were being
        // dropped: the row said gif and nothing else.
        MessageKind::Gif => with_words("[gif]", message.text.as_deref()),
        MessageKind::Voice => {
            // A length nobody has told us is not zero: a recording whose length
            // is unknown says what it is and leaves the time out, rather than
            // drawing a length that would be wrong for every recording but an
            // empty one.
            let secs = message.media.as_ref().and_then(|m| m.seconds);
            format!("▁▂▅▃▂  voice note{}",
                match secs {
                    Some(secs) => format!(" {}:{:02}", secs / 60, secs % 60),
                    None => String::new(),
                }
            )
        }
        // An audio file sent as a file keeps its name: it is what a person needs
        // to know what they are looking at, and the row was saying only that it
        // was audio.
        MessageKind::Audio => with_words(
            "[audio]",
            message.media.as_ref().and_then(|m| m.filename.as_deref()),
        ),
        MessageKind::Document => format!(
            "[{}]",
            message
                .media
                .as_ref()
                .and_then(|m| m.filename.clone())
                .unwrap_or_else(|| "document".into())
        ),
        MessageKind::Sticker => "[sticker]".to_string(),
        // A place and a contact card carry the words that name them, and a row
        // that said only "[location]" or "[contact]" threw the one thing a person
        // needs away.
        MessageKind::Location | MessageKind::LiveLocation => {
            with_words("[location]", message.text.as_deref())
        }
        MessageKind::Contact | MessageKind::Contacts => {
            with_words("[contact]", message.text.as_deref())
        }
        MessageKind::Poll => with_words(
            "[poll]",
            message.poll.as_ref().map(|poll| poll.question.as_str()),
        ),
        MessageKind::System => message.text.clone().unwrap_or_default(),
        MessageKind::Call => "[call]".to_string(),
    }
}

/// A status broadcast is the one chat a linked device cannot read: WhatsApp never
/// gives a companion other people's statuses, so a thread there that looks empty
/// is not an empty conversation and must not say it is one.
fn is_status_broadcast(open: &crate::app::OpenChat) -> bool {
    ChatKind::of_jid(&open.jid) == ChatKind::Status
}

fn draw_thread(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let block = Block::default().style(Style::default().bg(palette::GROUND));
    frame.render_widget(block, area);

    let Some(open) = &app.open else {
        frame.render_widget(
            Paragraph::new(Span::styled(
                "  pick a chat",
                Style::default().fg(palette::FAINT),
            )),
            area,
        );
        return;
    };

    let header = Rect { height: 1, ..area };
    // A reply adds one row above the box: the message being quoted, named, so
    // the person can see what the answer will be attached to before sending it.
    let quoting = app.reply_to.is_some();
    let composer_rows = 2 + u16::from(quoting) + (app.composer.matches('\n').count() as u16).min(3);
    let body = Rect {
        y: area.y + 2,
        height: area.height.saturating_sub(2 + composer_rows),
        ..area
    };
    let composer = Rect {
        y: area.y + area.height - composer_rows,
        height: composer_rows,
        ..area
    };

    // Messages that arrived below the message being read: the header says how
    // many, and which key brings them into view. The name is drawn into the
    // room that leaves, so a long name is cut rather than drawn under the note.
    let note = if open.below_fold > 0 {
        Some(format!("{} new below · G ", open.below_fold))
    } else {
        None
    };
    let note_width = note
        .as_ref()
        .map(|n| n.chars().count() as u16)
        .unwrap_or(0)
        .min(area.width);

    // The header's dim slot carries what is known about the person and whether
    // this chat's messages disappear, which is where WhatsApp Web puts both. The
    // name takes the room the slot does not: a long name used to run past the
    // edge and take the slot with it.
    let header_note = if open.loading {
        String::from("loading…")
    } else {
        open.header_note(chrono::Utc::now().timestamp_millis())
    };
    let header_room = (area.width - note_width) as usize;
    let name_room = header_room.saturating_sub(header_note.chars().count() + 3);
    let title = Line::from(vec![
        Span::styled(
            format!(" {}", truncate(&open.name, name_room)),
            Style::default().fg(palette::TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(header_note, Style::default().fg(palette::DIM)),
    ]);
    frame.render_widget(
        Paragraph::new(title),
        Rect {
            width: area.width - note_width,
            ..header
        },
    );
    if let Some(note) = note {
        frame.render_widget(
            Paragraph::new(Span::styled(note, Style::default().fg(palette::ACCENT))),
            Rect {
                x: area.x + area.width - note_width,
                width: note_width,
                ..header
            },
        );
    }
    // The row under the header is the divider, or the find line when one is up:
    // the line takes the divider's row, so nothing below it moves and the index
    // measures the same messages it did a moment ago.
    match &app.thread_find {
        Some(find) => {
            let counter = find.counter();
            let hint = if find.ids.is_empty() {
                "esc closes"
            } else {
                "enter next · N back · esc"
            };
            // The counter and the keys are one right-aligned run: two runs with
            // their own rooms left the keys cut to a single ellipsis.
            let right = format!("{counter}  {hint}");
            let right = truncate(&right, (area.width as usize / 2).max(8));
            let right_room = right.chars().count();
            let left_room = (area.width as usize).saturating_sub(right_room + 1).max(6);
            let left = Line::from(vec![
                Span::styled(" find · ", Style::default().fg(palette::ACCENT_DIM)),
                Span::styled(
                    truncate(find.query.trim(), left_room.saturating_sub(8)),
                    Style::default().fg(palette::TEXT),
                ),
            ]);
            frame.render_widget(
                Paragraph::new(left),
                Rect {
                    y: area.y + 1,
                    height: 1,
                    width: left_room as u16,
                    ..area
                },
            );
            frame.render_widget(
                Paragraph::new(Span::styled(right, Style::default().fg(palette::DIM))),
                Rect {
                    x: area.x + area.width.saturating_sub(right_room as u16),
                    y: area.y + 1,
                    height: 1,
                    width: right_room as u16,
                    ..area
                },
            );
        }
        None => {
            frame.render_widget(
                Paragraph::new(Span::styled(
                    "─".repeat(area.width as usize),
                    Style::default().fg(palette::LINE),
                )),
                Rect {
                    y: area.y + 1,
                    height: 1,
                    ..area
                },
            );
        }
    }

    // Only the messages the viewport touches are laid out. The index says which
    // ones those are, and holds numbers rather than lines, so a chat that is
    // mostly above the fold costs nothing to scroll past (ui-spec 9.1).
    // The width a picture will be asked for at. Drawing is the only place that
    // knows it, so it is recorded here and read after the frame.
    app.thread_width.set(body.width);
    let mut index = app.index.borrow_mut();
    // The store says whether there is more history than it has handed over, and
    // the index counts the line that says so above the oldest message. A channel's
    // history is posts and pgup there asks the server, not the store, so the line
    // says posts rather than calling everything a message.
    let more_above_line = if open.jid.ends_with("@newsletter") {
        "  older posts above · pgup"
    } else {
        "  older messages above · pgup"
    };
    index.set_more_above(open.has_more, more_above_line);
    // The name above a message carries information in a group, where several
    // people speak, and none in a one-to-one chat, where it is the same name on
    // every row. WhatsApp Web draws it only in groups, and at 64x16 the row it
    // costs is one of the few there are.
    let names = matches!(
        joney_protocol::ChatKind::of_jid(&open.jid),
        joney_protocol::ChatKind::Group | joney_protocol::ChatKind::Broadcast
    );
    index.sync(&open.messages, body.width, names, open.unread_from.as_deref());
    let height = body.height as usize;
    let total = index.total();
    let max_scroll = total.saturating_sub(height);

    let mut view = app.view.borrow_mut();
    // A view that was anchored to a message stays on that message, so a chat
    // that keeps arriving does not drag the reader away from what they were
    // reading. At the bottom there is no anchor and the newest line wins.
    let mut from_bottom = match &view.anchor {
        Some((id, offset)) => index
            .first_line_of(id)
            .map(|first| total.saturating_sub(first + offset + height))
            .unwrap_or(view.from_bottom),
        None => view.from_bottom,
    }
    .min(max_scroll);
    // The cursor has to stay in sight. Jumping to a quoted message, or walking
    // the cursor past the edge of the window, would otherwise move a mark
    // nobody can see: the window follows it here, before anything is drawn.
    if app.cursor_moved
        && let Some(cursor) = app.cursor.as_deref()
        && let Some(first) = index.first_line_of(cursor)
    {
        let top = total.saturating_sub(height + from_bottom);
        if first < top {
            from_bottom = total.saturating_sub(height + first).min(max_scroll);
            view.anchor = None;
        } else if first >= top + height {
            from_bottom = total
                .saturating_sub(first + 1)
                .min(max_scroll);
            view.anchor = None;
        }
    }
    let visible = index.visible(&open.messages, body.width, height, from_bottom, names);
    // Remember the top of the view for the next frame.
    if from_bottom == 0 {
        view.anchor = None;
    } else {
        let top = total.saturating_sub(height + from_bottom);
        // The note above the oldest message is a line with no message on it, so a
        // view parked there has no message to anchor to: anchoring to the first
        // one would scroll the note off on the next frame.
        view.anchor = index.id_at_line(top).and_then(|id| {
            index
                .first_line_of(id)
                .filter(|&first| first <= top)
                .map(|first| (id.clone(), top - first))
        });
    }
    view.from_bottom = from_bottom;
    let top_line = total.saturating_sub(height + from_bottom);
    drop(view);
    drop(index);
    frame.render_widget(Paragraph::new(visible).wrap(Wrap { trim: false }), body);

    // A chat with nothing in it drew an empty pane, which reads as a client that
    // has failed to load rather than a conversation with no messages yet. The
    // two states are different and the app knows which one it is in: a page that
    // has not arrived is loading, and one that arrived empty is empty.
    if open.messages.is_empty() {
        let words = if open.loading {
            "loading messages…"
        } else if is_status_broadcast(open) {
            "a linked device is not given other people's statuses"
        } else {
            "no messages here yet"
        };
        let row = body.y + body.height.saturating_sub(1) / 2;
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                centre(words, body.width),
                Style::default().fg(palette::FAINT),
            ))),
            Rect {
                y: row,
                height: 1,
                ..body
            },
        );
    }

    // The cursor marks the message that actions apply to. It is drawn in the
    // gutter of the message's first line, so the text itself never moves.
    if let Some(cursor) = &app.cursor {
        let index = app.index.borrow();
        if let Some(first) = index.first_line_of(cursor) {
            let top = body.y as i32 + first as i32 - top_line as i32;
            if top >= body.y as i32 && top < (body.y + body.height) as i32 {
                if let Some(cell) = frame.buffer_mut().cell_mut((body.x, top as u16)) {
                    cell.set_symbol("▸");
                    cell.set_fg(palette::ACCENT);
                }
            }
        }
    }

    // Inline photos land on the rows the text pass reserved. A picture that has
    // not arrived leaves them blank with the [photo] line above saying what they
    // are, so nothing jumps when it does.
    draw_tiles(frame.buffer_mut(), body, open, app, top_line);

    // Composer
    let composer_style = if app.focus == Focus::Composer {
        Style::default().fg(palette::TEXT)
    } else {
        Style::default().fg(palette::DIM)
    };
    let placeholder = if is_status_broadcast(open) {
        String::from("statuses are posted from your phone")
    } else {
        format!("message {}", open.name)
    };
    let mut box_area = composer;
    if quoting {
        let who = match app.quoted() {
            Some(quoted) if quoted.from_me => String::from("you"),
            Some(quoted) if !quoted.sender_name.trim().is_empty() => quoted.sender_name.clone(),
            Some(_) => String::from("them"),
            None => String::from("a message that has gone"),
        };
        // The quoted message is named by the same words the thread draws, so a
        // reply to a photo with no caption says what is being answered instead of
        // showing the name and then nothing at all.
        let said = app
            .quoted()
            .map(body_text)
            .unwrap_or_default()
            .replace('\n', " ");
        let room = (composer.width as usize).saturating_sub(who.chars().count() + 4);
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!(" ↳ {who} · {}", truncate(&said, room)),
                Style::default().fg(palette::ACCENT_DIM),
            )),
            Rect {
                y: composer.y,
                height: 1,
                ..composer
            },
        );
        box_area = Rect {
            y: composer.y + 1,
            height: composer.height.saturating_sub(1),
            ..composer
        };
    }
    let typed = if app.composer.is_empty() {
        // An empty box says what it is for. This was computed and never drawn,
        // so an empty box was a blank line with nothing to say which chat it
        // would send to.
        let room = (box_area.width as usize).saturating_sub(1).max(1);
        vec![format!(" {}", truncate(&placeholder, room))]
    } else {
        let room = (box_area.width as usize).saturating_sub(1).max(1);
        let rows = (box_area.height as usize).saturating_sub(1).max(1);
        let mut wrapped = wrap_text(&app.composer, room);
        // The box is a few rows tall and the text can be longer than that: what
        // is on screen is the end of it, which is what was typed last.
        let start = wrapped.len().saturating_sub(rows);
        wrapped.drain(..start);
        wrapped
            .into_iter()
            .map(|line| format!(" {line}"))
            .collect::<Vec<String>>()
    };
    let empty = app.composer.is_empty();
    let lines: Vec<Line> = typed
        .into_iter()
        .map(|line| {
            let style = if empty {
                Style::default().fg(palette::FAINT)
            } else {
                composer_style
            };
            Line::from(Span::styled(line, style))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), box_area);
    if app.focus == Focus::Composer {
        // The caret is the terminal's own cursor rather than a glyph: it is what
        // a person reads as "typing here", and it sits where the next character
        // will go. The text before it is wrapped on its own, so its last line is
        // the line the caret is on, and the box shows the tail of a long message.
        let room = (box_area.width as usize).saturating_sub(1).max(1);
        let rows = (box_area.height as usize).saturating_sub(1).max(1);
        let before: String = app.composer.chars().take(app.composer_caret).collect();
        let before_lines = wrap_text(&before, room);
        let caret_line = before_lines.len().saturating_sub(1);
        // A character can be two columns wide and the caret sits in columns,
        // so counting characters put it inside the letter before it whenever
        // the last thing typed was wide.
        let caret_col = before_lines
            .last()
            .map(|line| {
                use unicode_width::UnicodeWidthChar;
                line.chars().map(|c| c.width().unwrap_or(1)).sum::<usize>()
            })
            .unwrap_or(0);
        let shown_from = wrap_text(&app.composer, room)
            .len()
            .max(1)
            .saturating_sub(rows);
        let x = box_area
            .x
            .saturating_add(1)
            .saturating_add(caret_col as u16)
            .min(box_area.x + box_area.width.saturating_sub(1));
        let y = box_area
            .y
            .saturating_add(caret_line.saturating_sub(shown_from) as u16)
            .min(box_area.y + box_area.height.saturating_sub(1));
        frame.set_cursor_position((x, y));
    }
    // While a card is up the keyboard is the card's, and this line would be
    // describing what enter does in a box that does not have the keyboard: the
    // card says its own keys instead.
    if !app.overlay_up() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                if is_status_broadcast(open) {
                    // Short enough to survive a narrow pane: the placeholder above
                    // already says where statuses are posted from, and this is the
                    // one key that does something here.
                    " ctrl-t posts yours"
                } else {
                    " enter send · ctrl-j newline · esc back · ctrl-q quit"
                },
                Style::default().fg(palette::FAINT),
            )),
            Rect {
                y: composer.y + composer.height - 1,
                height: 1,
                ..composer
            },
        );
    }
}

#[cfg(test)]
mod anchor_tests {
    use super::*;
    use crate::app::{App, OpenChat, Outcome};
    use joney_protocol::Reply;
    use joney_protocol::Command;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn message(i: usize) -> Message {
        let mut m = Message::new(
            format!("m{i}"),
            "c@s.whatsapp.net".to_string(),
            1_700_000_000_000 + i as i64,
        );
        m.sender_name = "Aarav".to_string();
        m.kind = MessageKind::Text;
        m.text = Some(format!("message {i}"));
        m
    }

    fn app_with(count: usize) -> App {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".to_string(),
            name: "Aarav".to_string(),
            messages: (0..count).map(message).collect(),
            ..Default::default()
        });
        app.focus = Focus::Thread;
        app
    }

    fn app_with_an_open_chat() -> App {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: String::from("919800000001@s.whatsapp.net"),
            name: String::from("Meera"),
            ..Default::default()
        });
        app.focus = Focus::Thread;
        app
    }

    fn rows(app: &App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal.draw(|frame| draw(frame, app)).expect("draw");
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height)
            .map(|y| {
                let mut row = String::new();
                for x in 0..buffer.area.width {
                    row.push_str(buffer[(x, y)].symbol());
                }
                row
            })
            .collect()
    }

    /// A frame holding the three things that make a thread hard to measure - a
    /// message long enough to wrap, a poll card that grows under its question,
    /// and a message that was edited - with the unread divider above them. The
    /// rows are printed so the frame can be read the way a person reads it, and
    /// the assertions are the order they have to come in.
    #[test]
    fn a_thread_frame_with_a_wrapped_message_a_poll_and_an_edit_reads_in_order() {
        let mut app = App::default();
        let mut first = Message::new("m1", "c@s.whatsapp.net", 10);
        first.sender_name = "Meera".into();
        first.text = Some(String::from(
            "a message long enough to wrap more than once at the narrowest width, so its height is what every row below it is measured by",
        ));
        let mut poll = Message::new("m2", "c@s.whatsapp.net", 20);
        poll.sender_name = "Aarav".into();
        poll.kind = MessageKind::Poll;
        poll.poll = Some(joney_protocol::Poll {
            question: String::from("Where?"),
            options: vec![
                joney_protocol::PollOption {
                    name: String::from("Here"),
                    votes: 0,
                    voters: None,
                },
                joney_protocol::PollOption {
                    name: String::from("There"),
                    votes: 0,
                    voters: None,
                },
            ],
            max_answers: 1,
            my_votes: vec![String::from("Here")],
        });
        let mut edited = Message::new("m3", "c@s.whatsapp.net", 30);
        edited.sender_name = "Meera".into();
        edited.text = Some(String::from("the words after the edit"));
        edited.edited_at = Some(31);
        app.open = Some(OpenChat {
            jid: String::from("c@s.whatsapp.net"),
            name: String::from("Meera"),
            unread_from: Some(String::from("m2")),
            messages: vec![first, poll, edited],
            ..Default::default()
        });
        app.focus = Focus::Thread;

        // 64x20 is the smallest frame the app draws at all; anything narrower
        // says so instead of drawing.
        let frame = rows(&app, 64, 20);
        for row in &frame {
            println!("|{row}|");
        }
        let at = |needle: &str| {
            frame
                .iter()
                .position(|row| row.contains(needle))
                .unwrap_or_else(|| panic!("the frame does not show {needle:?}"))
        };
        let tail = at("measured");
        let question = at("Where?");
        let answer = at("your answer, not the counts");
        let words = at("the words after the edit");
        assert!(tail < question, "the wrapped message comes first");
        assert!(
            question < answer,
            "the card's own line sits under its question"
        );
        assert!(answer < words, "and the edited message comes after the card");
    }

    /// The two things in a thread that reserve rows rather than write text are
    /// a photo and a quote. Both are drawn from the height the index measured,
    /// so the frame is where the reservation can be seen: the photo's block is
    /// blank under its own line, the message after it starts below the block,
    /// and a quote sits on the row directly under the name it belongs to.
    #[test]
    fn a_photo_and_a_quote_reserve_the_rows_they_are_measured_with() {
        let mut app = App::default();
        let mut quote = Message::new("m1", "c@s.whatsapp.net", 10);
        quote.sender_name = "Meera".into();
        quote.text = Some(String::from("an answer to something earlier"));
        quote.reply_preview = Some(String::from("the words being answered"));
        let mut photo = Message::new("m2", "c@s.whatsapp.net", 20);
        photo.sender_name = "Meera".into();
        photo.kind = MessageKind::Image;
        photo.text = Some(String::from("look at this"));
        photo.media = Some(joney_protocol::Media {
            state: joney_protocol::MediaState::Ready,
            local_path: Some(String::from("C:/tmp/not-here.png")),
            ..Default::default()
        });
        let mut after = Message::new("m3", "c@s.whatsapp.net", 30);
        after.sender_name = "Aarav".into();
        after.text = Some(String::from("after the photo"));
        app.open = Some(OpenChat {
            // A group, because this test reads the name rows above a quote and a
            // photo: a one-to-one chat does not draw them.
            jid: String::from("1203630@g.us"),
            name: String::from("Meera"),
            messages: vec![quote, photo, after],
            ..Default::default()
        });
        app.focus = Focus::Thread;

        let frame = rows(&app, 100, 30);
        for row in &frame {
            println!("|{row}|");
        }
        let at = |needle: &str| {
            frame
                .iter()
                .position(|row| row.contains(needle))
                .unwrap_or_else(|| panic!("the frame does not show {needle:?}"))
        };

        let quoted = at("the words being answered");
        assert!(
            frame[quoted - 1].contains("Meera"),
            "the quote is under its own name: {:?}",
            frame[quoted - 1]
        );

        let reserved = crate::app::TILE_ROWS as usize;
        let said = at("[photo]");
        // Where the thread's own text starts, taken from the name above the
        // photo: the list pane on the left has its own words and icons.
        let pane = frame[said - 1].chars().take_while(|c| *c != 'M').count();
        for offset in 1..=reserved {
            assert!(
                frame[said + offset].chars().skip(pane).all(|c| c == ' '),
                "row {offset} of the photo's block is blank in the thread: {:?}",
                frame[said + offset]
            );
        }
        let next = at("after the photo");
        assert!(
            next > said + reserved,
            "the message after the photo starts below its block: {next} against {}",
            said + reserved
        );
    }

    /// The list pane is what a person looks at first, and it has to hold four
    /// things on one row: a name, a preview, a time and a count. This prints the
    /// frame at the smallest screen and asserts the parts that must not be
    /// pushed off it.
    #[test]
    fn a_list_frame_keeps_the_time_and_the_count_on_their_rows() {
        let make = |jid: &str, ts: i64, name: &str| joney_protocol::Chat {
            jid: jid.to_string(),
            name: name.to_string(),
            last_message_at: ts,
            ..Default::default()
        };
        let mut app = App::default();
        let mut long = make(
            "919800000001@s.whatsapp.net",
            300,
            "Meera Ramanathan the third of her name",
        );
        long.preview = Some(String::from(
            "a preview long enough that it cannot fit on the row beside a time",
        ));
        long.unread = true;
        long.unread_count = Some(12);
        let mut pinned = make("919800000002@s.whatsapp.net", 200, "Office");
        pinned.preview = Some(String::from("see you at six"));
        pinned.pinned = true;
        let mut draft = make("919800000003@s.whatsapp.net", 100, "Aarav");
        draft.preview = Some(String::from("where were we"));
        draft.draft = Some(String::from("half a reply"));
        app.chats = vec![long, pinned, draft];
        app.selected = 1;

        let frame = rows(&app, 64, 16);
        for row in &frame {
            println!("|{row}|");
        }
        // The pane is a share of the width, not a fixed count, so the rows are
        // read whole: what matters is that every chat has its time, the count is
        // on the unread one, and a draft shows as the preview.
        let with_times = frame.iter().filter(|row| row.contains('/')).count();
        assert!(
            with_times >= 3,
            "each of the three chats shows its time: {frame:?}"
        );
        assert!(
            frame.iter().any(|row| row.contains("12")),
            "the unread count is on its row: {frame:?}"
        );
        assert!(
            frame.iter().any(|row| row.contains("Draft: half a reply")),
            "a draft is shown as the preview: {frame:?}"
        );
        assert!(
            frame.iter().any(|row| row.contains("pick a chat")),
            "and an empty thread says what to do: {frame:?}"
        );
    }

    /// The search box makes one promise: it searched this device, and it says
    /// how much of it. This prints the frame with hits in it and checks the two
    /// things a person needs from it - what matched, and how far the search
    /// looked.
    #[test]
    fn a_search_frame_says_what_matched_and_how_much_was_searched() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: String::from("919800000001@s.whatsapp.net"),
            name: String::from("Meera"),
            last_message_at: 300,
            ..Default::default()
        }];
        let hit = |id: &str, chat: &str, name: &str, text: &str| {
            let mut message = Message::new(id, chat, 10);
            message.sender_name = name.to_string();
            message.text = Some(text.to_string());
            joney_protocol::SearchHit {
                chat_jid: chat.to_string(),
                chat_name: name.to_string(),
                message,
            }
        };
        let mut search = crate::search::Search::new(None);
        search.query = String::from("invoice");
        search.set_hits(
            vec![
                hit(
                    "m1",
                    "919800000001@s.whatsapp.net",
                    "Meera",
                    "the invoice is late",
                ),
                hit(
                    "m2",
                    "919800000001@s.whatsapp.net",
                    "Meera",
                    "invoice attached, look at the total",
                ),
            ],
            Some(12_480),
        );
        app.search = Some(search);

        let frame = rows(&app, 64, 16);
        for row in &frame {
            println!("|{row}|");
        }
        let shown = frame.join(" ");
        assert!(
            shown.contains("the invoice is late"),
            "the hit's words are on screen: {shown:?}"
        );
        assert!(
            shown.contains("12480") || shown.contains("12,480"),
            "the footer says how much was searched: {shown:?}"
        );
        assert!(
            shown.contains("invoice"),
            "the box shows the query: {shown:?}"
        );
    }

    /// The actions menu is the one place every thing a person can do to a
    /// message is listed, so it has to list exactly the things that message
    /// allows: an edit row on somebody else's message would be an offer the
    /// daemon refuses. This prints the frame for both cases.
    /// The thread drew a bare run of messages with only a clock on each, so a
    /// person scrolling a long conversation could not tell where one day ended.
    /// This frame holds one message from each of two days and reads the date
    /// label above the newer one.
    #[test]
    fn a_thread_frame_labels_the_day_above_its_first_message() {
        let start = 1_700_000_000_000i64;
        let mut older = Message::new("m1", "c@s.whatsapp.net", start);
        older.sender_name = "Meera".into();
        older.kind = MessageKind::Text;
        older.text = Some("the first day".into());
        let mut newer = Message::new("m2", "c@s.whatsapp.net", start + 2 * 86_400_000);
        newer.sender_name = "Meera".into();
        newer.kind = MessageKind::Text;
        newer.text = Some("the second day".into());
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".to_string(),
            name: "Meera".to_string(),
            messages: vec![older, newer],
            ..Default::default()
        });
        app.focus = Focus::Thread;
        let rows = rows(&app, 64, 16);
        for row in &rows {
            println!("{row}");
        }
        let label = crate::ui::day_line(start + 2 * 86_400_000, chrono::Utc::now().timestamp_millis());
        let at = rows
            .iter()
            .position(|row| row.contains(&label))
            .unwrap_or_else(|| panic!("the newer day is labelled: {rows:#?}"));
        let first = rows
            .iter()
            .position(|row| row.contains("the second day"))
            .expect("the newer message is drawn");
        let older = rows
            .iter()
            .position(|row| row.contains("the first day"))
            .expect("the older message is drawn");
        assert!(older < at, "the older day comes first: {older} vs {at}");
        assert!(
            at < first,
            "the label sits above the first message of its day: {at} vs {first}"
        );
    }

    #[test]
    fn an_actions_frame_lists_only_what_the_message_allows() {
        let mut app = App::default();
        let mut message = Message::new("m1", "c@s.whatsapp.net", 10);
        message.sender_name = "Meera".into();
        message.text = Some(String::from("their words"));
        app.open = Some(OpenChat {
            jid: String::from("c@s.whatsapp.net"),
            name: String::from("Meera"),
            messages: vec![message],
            ..Default::default()
        });
        app.focus = Focus::Thread;

        // Somebody else's message: no edit, no delete for everyone.
        let mut theirs = crate::actions::ActionsMenu::new(
            String::from("m1"),
            String::from("their words"),
            false,
        );
        theirs.copy = crate::actions::CopyTarget::Text;
        app.actions = Some(theirs);
        let frame = rows(&app, 64, 16);
        for row in &frame {
            println!("|{row}|");
        }
        let shown = frame.join(" ");
        assert!(shown.contains("reply"), "the menu lists reply: {shown:?}");
        assert!(shown.contains("copy the text"), "and copy: {shown:?}");
        assert!(
            !shown.contains("edit the text"),
            "but not an edit of words it does not own: {shown:?}"
        );
        assert!(
            !shown.contains("delete for everyone"),
            "nor a revoke of somebody else's message: {shown:?}"
        );

        // This account's own message: the two rows appear.
        let mut mine =
            crate::actions::ActionsMenu::new(String::from("m1"), String::from("my words"), false);
        mine.mine = true;
        mine.copy = crate::actions::CopyTarget::Text;
        app.actions = Some(mine);
        let frame = rows(&app, 64, 16);
        for row in &frame {
            println!("mine|{row}|");
        }
        let shown = frame.join(" ");
        assert!(
            shown.contains("edit the text"),
            "own words can be edited: {shown:?}"
        );
        assert!(
            shown.contains("delete for everyone"),
            "and taken back: {shown:?}"
        );
    }

    /// The group card is the densest screen in the app: who is in the group,
    /// who runs it, what the rules are and how long messages last. This prints
    /// the frame and checks the two things that would be wrong quietly - a
    /// member with no name showing a wire address instead of their number, and
    /// the card claiming a timer the group does not have.
    #[test]
    fn a_group_frame_names_people_by_number_and_says_the_rules() {
        let mut app = App::default();
        let mut card = crate::group::GroupCard::loading(String::from("120363000000000001@g.us"));
        card.info = Some(joney_protocol::GroupInfo {
            jid: String::from("120363000000000001@g.us"),
            name: String::from("Night shift"),
            topic: Some(String::from("what broke and who fixed it")),
            participant_count: 3,
            admin_count: 1,
            is_locked: true,
            is_announce: false,
            is_ephemeral: true,
            disappearing_secs: 86_400,
            is_join_approval_required: false,
            member_add_mode: None,
            is_parent: false,
            linked_parent_jid: None,
            participants: vec![
                joney_protocol::GroupParticipant {
                    jid: String::from("919800000001@s.whatsapp.net"),
                    name: String::from("Meera"),
                    is_admin: true,
                    is_super_admin: true,
                },
                joney_protocol::GroupParticipant {
                    jid: String::from("919800000002@s.whatsapp.net"),
                    name: String::from("Aarav"),
                    is_admin: false,
                    is_super_admin: false,
                },
                joney_protocol::GroupParticipant {
                    jid: String::from("919800000003@s.whatsapp.net"),
                    name: String::new(),
                    is_admin: false,
                    is_super_admin: false,
                },
            ],
        });
        app.group = Some(card);

        let frame = rows(&app, 100, 30);
        for row in &frame {
            println!("|{row}|");
        }
        let shown = frame.join(" ");
        assert!(shown.contains("Night shift"), "the group's name: {shown:?}");
        assert!(shown.contains("Meera"), "a member with a name: {shown:?}");
        assert!(
            shown.contains("919800000003"),
            "a member without one by number: {shown:?}"
        );
        assert!(
            !shown.contains("@s.whatsapp.net"),
            "and no wire address anywhere on the card: {shown:?}"
        );
        assert!(
            shown.contains("24 hours") || shown.contains("86400"),
            "the disappearing timer is said in words: {shown:?}"
        );
    }

    /// The list pane is as tall as the frame allows and each chat is two rows. With
    /// more chats than the pane holds, the list used to draw them all from the top,
    /// so the cursor walked below the bottom and the highlight vanished.
    #[test]
    fn a_long_chat_list_keeps_the_cursor_in_view() {
        let mut app = App::default();
        app.chats = (0..20)
            .map(|n| {
                let mut chat = joney_protocol::Chat {
                    jid: format!("{n}@s.whatsapp.net"),
                    name: format!("chat {n}"),
                    ..Default::default()
                };
                chat.last_message_at = 1_700_000_000_000 + n as i64;
                chat
            })
            .collect();
        app.selected = 19;
        let frame = rows(&app, 64, 16);
        for row in &frame {
            println!("|{row}|");
        }
        let shown = frame.join(" ");
        assert!(shown.contains("chat 19"), "the cursor is on screen: {shown:?}");
        assert!(
            !shown.contains("chat 0 "),
            "and the top of the list has scrolled off: {shown:?}"
        );
    }

    /// The info card answers the questions a person actually asks about one
    /// message: did it arrive, was it read, is it starred, and what did it say
    /// before it was edited. This prints the frame for a message this account
    /// sent, read, starred and edited once.
    #[test]
    fn an_info_frame_says_the_receipt_and_what_the_message_used_to_say() {
        let mut app = App::default();
        let mut message = Message::new("m1", "c@s.whatsapp.net", 10);
        message.sender_name = String::from("Aarav");
        message.from_me = true;
        message.text = Some(String::from("the words as they are now"));
        message.ack = joney_protocol::Ack::Read;
        message.starred = true;
        message.edited_at = Some(20);
        let mut card = crate::info::InfoCard::loading(
            String::from("c@s.whatsapp.net"),
            String::from("m1"),
        );
        card.set_info(joney_protocol::MessageInfo {
            message,
            ack: joney_protocol::Ack::Read,
            starred: true,
            edited_at: Some(20),
            edits: vec![joney_protocol::EditEntry {
                old_text: String::from("the words as they were"),
                at: 20,
            }],
        });
        app.info = Some(card);

        let frame = rows(&app, 64, 16);
        for row in &frame {
            println!("|{row}|");
        }
        let shown = frame.join(" ");
        assert!(shown.contains("read"), "the receipt in words: {shown:?}");
        assert!(
            !shown.contains("delivered"),
            "a read message is not described as merely delivered: {shown:?}"
        );
        assert!(
            shown.contains("the words as they are now"),
            "what it says now: {shown:?}"
        );
        assert!(
            shown.contains("the words as they were"),
            "and what it used to say: {shown:?}"
        );
        assert!(
            !shown.contains("@s.whatsapp.net"),
            "no wire address on the card: {shown:?}"
        );
    }

    /// The composer's key line says what enter does in the composer. While the
    /// starred list is up the keyboard is the list's, so the line has to go and
    /// the list has to say its own keys: otherwise the screen tells a person that
    /// enter sends a message when it opens the starred message instead.
    #[test]
    fn the_composer_stops_claiming_enter_sends_while_a_card_is_up() {
        let mut app = app_with(3);
        app.starred = Some(crate::starred::Starred::loading());
        if let Some(list) = app.starred.as_mut() {
            list.set_hits(
                (0..20)
                    .map(|i| joney_protocol::SearchHit {
                        chat_jid: String::from("c@s.whatsapp.net"),
                        chat_name: String::from("Meera"),
                        message: message(i),
                    })
                    .collect(),
            );
        }
        // A frame tall enough that the card does not cover the composer: at the
        // smallest size the card covers it, and the line would be missing for the
        // wrong reason.
        let frame = rows(&app, 100, 30);
        for row in &frame {
            println!("|{row}|");
        }
        let shown = frame.join(" ");
        assert!(
            !shown.contains("enter send"),
            "the composer no longer claims what enter does: {shown:?}"
        );
        assert!(shown.contains("u unstar"), "the card says its own keys: {shown:?}");
        assert!(shown.contains("esc closes"), "including how to leave it: {shown:?}");

        // And with no card up the composer's line is there, which is what makes
        // the check above a check on the card and not on a line that never draws.
        app.starred = None;
        let plain = rows(&app, 100, 30).join(" ");
        assert!(
            plain.contains("enter send"),
            "the line draws when nothing is up: {plain:?}"
        );
    }

    /// The screen is what the person reads, so the proof that a logged-out
    /// device keeps nothing is the frame itself: the thread's words, the row's
    /// preview and the half-written reply are drawn before the logout and are
    /// nowhere in the frame after it, while the banner saying why is.
    #[test]
    fn a_logged_out_frame_shows_none_of_the_words_it_was_reading() {
        let mut app = app_with(2);
        app.chats = vec![joney_protocol::Chat {
            jid: "c@s.whatsapp.net".into(),
            name: "Aarav".into(),
            preview: Some("a preview nobody should read".into()),
            ..Default::default()
        }];
        app.composer = String::from("half a reply");
        app.focus = Focus::Composer;

        let before = rows(&app, 90, 30).join("\n");
        assert!(
            before.contains("message 0"),
            "the thread is on screen to start with: {before}"
        );
        assert!(
            before.contains("a preview nobody should read"),
            "and so is the row's preview: {before}"
        );

        app.on_event(joney_protocol::Event::BridgeState {
            state: joney_protocol::BridgeConnState::LoggedOut,
            detail: Some("this account was logged out on the phone".into()),
        });

        let after = rows(&app, 90, 30).join("\n");
        assert!(
            !after.contains("message 0"),
            "the thread's words are gone: {after}"
        );
        assert!(
            !after.contains("a preview nobody"),
            "so is the row's preview: {after}"
        );
        assert!(!after.contains("half a reply"), "and the box: {after}");
        assert!(
            after.contains("logged out"),
            "the banner says why the screen is empty: {after}"
        );
    }

    /// An audio file sent as a file keeps its name on the row: "audio" alone does
    /// not say what the thing is.
    #[test]
    fn an_audio_file_draws_its_name() {
        let mut app = app_with(2);
        {
            let open = app.open.as_mut().expect("open");
            open.messages[0].kind = MessageKind::Audio;
            let mut media = joney_protocol::Media::default();
            media.filename = Some(String::from("song.mp3"));
            open.messages[0].media = Some(media);
            open.messages[1].kind = MessageKind::Audio;
        }
        let shown = rows(&app, 90, 30).join("\n");
        assert!(
            shown.contains("[audio] song.mp3"),
            "the file's name is drawn: {shown}"
        );
        assert!(
            shown.matches("[audio]").count() == 2,
            "and the file with no name still says it is audio: {shown}"
        );
    }

    /// A place and a contact card carry the words that name them, and a row that
    /// said only what kind of thing it is threw the one thing a person needs away.
    #[test]
    fn a_place_and_a_contact_card_draw_what_they_name() {
        let mut app = app_with(2);
        {
            let open = app.open.as_mut().expect("open");
            open.messages[0].kind = MessageKind::Location;
            open.messages[0].text = Some(String::from("Cafe Coffee Day"));
            open.messages[1].kind = MessageKind::Contact;
            open.messages[1].text = Some(String::from("Meera"));
        }
        let shown = rows(&app, 90, 30).join("\n");
        assert!(
            shown.contains("[location] Cafe Coffee Day"),
            "the place is named: {shown}"
        );
        assert!(
            shown.contains("[contact] Meera"),
            "and so is the person: {shown}"
        );
    }

    /// A gif can carry words like any other media, and the row draws them rather
    /// than saying only what kind of thing it is.
    #[test]
    fn a_gif_draws_the_words_it_came_with() {
        let mut app = app_with(1);
        {
            let open = app.open.as_mut().expect("open");
            open.messages[0].kind = MessageKind::Gif;
            open.messages[0].text = Some(String::from("look at this"));
        }
        let shown = rows(&app, 90, 30).join("\n");
        assert!(
            shown.contains("[gif] look at this"),
            "the gif's words are drawn: {shown}"
        );
    }

    /// A recording whose length nobody has told us says what it is and leaves the
    /// time out. "0:00" is a length, and it would be wrong for every recording
    /// A message that did not go says so on its own row, and at the narrowest
    /// screen the words do not push the name off the line.
    #[test]
    fn a_failed_message_says_so_on_its_row_at_the_narrowest_screen() {
        let mut app = app_with(1);
        {
            let open = app.open.as_mut().expect("open");
            open.messages[0].from_me = true;
            open.messages[0].ack = joney_protocol::Ack::Failed;
            open.messages[0].sender_name = String::from("Aarav Singh");
        }
        let shown = rows(&app, 64, 16).join("\n");
        assert!(
            shown.contains("not sent"),
            "the row says the message did not go: {shown}"
        );
        assert!(
            shown.contains("Aarav"),
            "and the name is still on the line: {shown}"
        );
    }

    /// but an empty one.
    #[test]
    fn a_voice_note_with_no_known_length_shows_no_time() {
        let mut app = app_with(1);
        app.open.as_mut().expect("open").messages[0].kind = MessageKind::Voice;
        let shown = rows(&app, 90, 30).join("\n");
        assert!(
            shown.contains("voice note"),
            "the row says what it is: {shown}"
        );
        assert!(!shown.contains("0:00"), "and invents no length: {shown}");

        // A length that is known is drawn.
        let mut app = app_with(1);
        {
            let open = app.open.as_mut().expect("open");
            open.messages[0].kind = MessageKind::Voice;
            let mut media = joney_protocol::Media::default();
            media.seconds = Some(75);
            open.messages[0].media = Some(media);
        }
        let shown = rows(&app, 90, 30).join("\n");
        assert!(shown.contains("1:15"), "a known length is drawn: {shown}");
    }

    /// 64x16 is the narrowest screen the app draws, and a photo there is the
    /// tightest a media row ever gets. One message only, so the photo is the row
    /// on screen rather than scrolled off the top: the line naming it has to fit
    /// and the tile has to keep at least one row of half blocks.
    #[test]
    fn a_photo_draws_at_the_narrowest_screen() {
        let mut app = app_with(1);
        {
            let open = app.open.as_mut().expect("open");
            let message = &mut open.messages[0];
            message.kind = MessageKind::Image;
            message.text = Some("look at this one".into());
            let mut media = joney_protocol::Media::default();
            media.kind = joney_protocol::MediaKind::Image;
            media.mime = "image/png".into();
            media.state = MediaState::Ready;
            media.local_path = Some("a.png".into());
            message.media = Some(media);
        }
        let pixels: Vec<u8> = [255u8, 0, 0].repeat(32 * 24);
        let tile = crate::tile::Tile::from_rgb(&pixels, 32, 24).expect("a tile");
        app.tiles.borrow_mut().insert("a.png".to_string(), tile);

        // Where there is room for the whole thing, the line naming it and the
        // picture under it are both there: 72 is the next width up from the
        // minimum, 80 and 120 are what terminals usually are.
        for (width, height) in [(72u16, 20u16), (80, 24), (120, 40)] {
            let roomy = rows(&app, width, height);
            // The day label above the message costs one row, so at the two tightest
            // sizes the label is what gives way: the caption and the picture under
            // it still prove the row is there. Where there is room the line naming
            // the photo is on screen too.
            assert!(
                roomy.iter().any(|row| row.contains("look at this one")),
                "the caption is on screen at {width}x{height}: {roomy:?}"
            );
            if width >= 120 {
                assert!(
                    roomy.iter().any(|row| row.contains("[photo]")),
                    "the photo line is on screen at {width}x{height}: {roomy:?}"
                );
            }
            assert!(
                roomy.iter().any(|row| row.contains('\u{2580}')),
                "the tile draws at {width}x{height}: {roomy:?}"
            );
        }

        // At 64x16 the pane is shorter than the picture, so the top of it is
        // scrolled away. The part that fits is drawn anyway: blank rows where a
        // photo was reserved read as a picture that failed to load.
        let tight = rows(&app, 64, 16);
        assert!(
            tight.iter().any(|row| row.contains('\u{2580}')),
            "the picture shows the part that fits at 64x16: {tight:?}"
        );
        assert_eq!(tight.len(), 16, "the frame is the size that was asked for");
    }

    /// A photo whose bytes have not arrived yet reserves blank rows. On a short
    /// pane the [photo] line above those rows is scrolled away, so the first row
    /// that is visible says what is coming: a gap with no reason for it reads as
    /// a broken picture.
    #[test]
    fn a_photo_still_loading_says_so_when_its_label_scrolled_away() {
        let mut app = app_with(1);
        {
            let open = app.open.as_mut().expect("open");
            let message = &mut open.messages[0];
            message.kind = MessageKind::Image;
            message.text = None;
            let mut media = joney_protocol::Media::default();
            media.kind = joney_protocol::MediaKind::Image;
            media.mime = "image/png".into();
            media.state = MediaState::Ready;
            media.local_path = Some("a.png".into());
            message.media = Some(media);
        }
        // No tile in the cache: the daemon has not answered with the pixels yet.
        let drawn = rows(&app, 64, 16);
        assert!(
            drawn.iter().any(|row| row.contains("[photo]")),
            "the pane says a photo is coming at 64x16: {drawn:?}"
        );
        assert!(
            !drawn.iter().any(|row| row.contains('\u{2580}')),
            "and draws no half blocks before the pixels arrive: {drawn:?}"
        );
    }

    /// The index counts rows with its own wrapper and the thread draws them with
    /// ratatui's Paragraph. If the two ever disagree by a row, the scroll
    /// position, the cursor row and the photo offsets all drift by that much, so
    /// they are compared here at the thread's narrowest width: one case that has
    /// to break mid-word, one that has words and double spaces to break at.
    #[test]
    fn the_index_wraps_the_same_way_the_paragraph_draws() {
        let width = 34u16;
        let cases = [
            "A".repeat(200),
            String::from(
                "the  quick brown fox  jumped over the lazy dog and kept running until the line ran out of room",
            ),
        ];
        for text in cases {
            let mut message = message(1);
            message.text = Some(text.clone());
            let logical = message_lines(&message, width, true);
            // The thread draws the index's own wrapped lines, so this is the pair
            // that has to agree: the wrapped lines, and the rows the Paragraph
            // makes of them.
            let wrapped = crate::index::wrap_lines(logical, width);
            let counted = wrapped
                .iter()
                .filter(|line| line.to_string().chars().any(|c| !c.is_whitespace()))
                .count();

            let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, width, 60));
            let paragraph = Paragraph::new(wrapped).wrap(Wrap { trim: false });
            ratatui::widgets::Widget::render(paragraph, Rect::new(0, 0, width, 60), &mut buf);
            let mut drawn = 0;
            for y in 0..60u16 {
                let has = (0..width).any(|x| !buf[(x, y)].symbol().trim().is_empty());
                if has {
                    drawn += 1;
                }
            }
            assert_eq!(
                drawn, counted,
                "the index counts the rows the paragraph draws for {text:?}"
            );
        }
    }

    /// The list pane is 24 columns wide at the smallest screen. A long name, a
    /// long preview and an unread badge share those 24, and the time and the
    /// count are the two things that must not be pushed off the row: a name can
    /// lose its end, a number nobody can see cannot be acted on.
    /// A count can be any size and the badge has four columns, so past a
    /// thousand it says 999+ instead of widening and pushing the time off.
    #[test]
    fn a_huge_unread_count_stops_at_999_plus() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: "919999999998@s.whatsapp.net".into(),
            name: "Meera".into(),
            preview: Some(String::from("hello")),
            last_message_at: chrono::Local::now().timestamp_millis(),
            unread: true,
            unread_count: Some(12_345),
            ..Default::default()
        }];
        app.focus = Focus::List;

        let drawn = rows(&app, 64, 16);
        let all = drawn.join("\n");
        assert!(all.contains("999+"), "the badge is capped: {all}");
        assert!(
            !all.contains("12345"),
            "and it does not print the whole number: {all}"
        );
        let name_row = drawn
            .iter()
            .find(|row| row.contains("Meera"))
            .unwrap_or_else(|| panic!("the name is on screen: {drawn:?}"));
        assert!(
            name_row.contains("am") || name_row.contains("pm"),
            "the time stays on the row: {name_row:?}"
        );
    }

    /// The status row holds the connection state, the sentence and the clock, and
    /// it is one row. A long sentence used to run past the right edge and take
    /// the clock with it; it is cut to what is left now, and says so with an
    /// ellipsis, because a refusal's reason is often at the end of it.
    /// A banner is one row, so it is cut where it ends rather than running past
    /// the edge, and the panes keep their rows while it is up.
    /// The thread header holds the chat's name and, in the dim slot beside it,
    /// the presence line and whether its messages disappear. A long name used to
    /// run past the edge and take the slot with it, so the name is cut instead.
    /// One, two and three toasts draw above the status row at the smallest frame
    /// the UI draws, and the composer and the status line keep their rows.
    #[test]
    fn toasts_stack_above_the_status_row_without_eating_the_composer() {
        for count in 1..=3 {
            let mut app = app_with_an_open_chat();
            for i in 0..count {
                app.toast(&format!("note {i}"));
            }
            let drawn = rows(&app, 80, 24);
            let all = drawn.join("\n");
            for i in 0..count {
                assert!(
                    all.contains(&format!("note {i}")),
                    "{count} toast(s): note {i} is on screen: {all}"
                );
            }
            assert!(
                all.contains("message Meera"),
                "{count} toast(s): the composer keeps its row: {all}"
            );
            assert!(
                all.contains("enter send"),
                "{count} toast(s): and the key line under it keeps its row: {all}"
            );
            let last = drawn.last().expect("a status row");
            assert!(
                last.contains("am") || last.contains("pm"),
                "{count} toast(s): the status row, with its clock, is the last row: {last:?}"
            );
        }
    }

    /// The smallest frame the UI draws, with all three toasts up. Three toast
    /// rows at the minimum height is where the layout has the least to give, so
    /// the composer, the key line under it and the status row are each checked
    /// there too rather than only at 80x24.
    #[test]
    fn three_toasts_at_the_smallest_frame_still_leave_the_composer_and_key_line() {
        let mut app = app_with_an_open_chat();
        for i in 0..3 {
            app.toast(&format!("note {i}"));
        }
        let drawn = rows(&app, 64, 16);
        let all = drawn.join("\n");
        for i in 0..3 {
            assert!(
                all.contains(&format!("note {i}")),
                "note {i} is on screen at 64x16: {all}"
            );
        }
        assert!(
            all.contains("message Meera"),
            "the composer keeps its row at 64x16: {all}"
        );
        assert!(
            all.contains("enter send"),
            "the key line under it keeps its row at 64x16: {all}"
        );
        let last = drawn.last().expect("a status row");
        assert!(
            last.contains("am") || last.contains("pm"),
            "the status row, with its clock, is the last row at 64x16: {last:?}"
        );
    }

    /// Three at a time: a fourth pushes the oldest out, and the frame shows the
    /// three that are left.
    #[test]
    fn a_fourth_toast_pushes_the_oldest_out() {
        let mut app = app_with_an_open_chat();
        for i in 0..4 {
            app.toast(&format!("note {i}"));
        }
        assert_eq!(app.toasts.len(), crate::app::TOAST_LIMIT);
        let all = rows(&app, 80, 24).join("\n");
        assert!(!all.contains("note 0"), "the oldest went: {all}");
        assert!(all.contains("note 1") && all.contains("note 2") && all.contains("note 3"));
    }

    /// A toast goes when its moment passes, whether or not anything else is
    /// happening: the frame after the four seconds does not have it.
    #[test]
    fn a_toast_goes_when_its_moment_passes() {
        let mut app = app_with_an_open_chat();
        app.toast("a note");
        assert_eq!(app.toasts.len(), 1);
        for toast in &mut app.toasts {
            toast.until = std::time::Instant::now() - std::time::Duration::from_millis(1);
        }
        app.tick();
        assert!(app.toasts.is_empty(), "the note has gone");
        let all = rows(&app, 80, 24).join("\n");
        assert!(!all.contains("a note"), "{all}");
    }

    /// Below the smallest frame the UI draws the size it needs and nothing else,
    /// so a toast cannot push that message around or draw on a screen that is
    /// not there.
    #[test]
    fn a_toast_draws_nothing_below_the_smallest_frame() {
        for count in 1..=3 {
            let mut app = app_with_an_open_chat();
            for i in 0..count {
                app.toast(&format!("note {i}"));
            }
            let all = rows(&app, 30, 10).join("\n");
            assert!(
                all.contains("at least 64x16"),
                "{count} toast(s) at 30x10: the size message is what draws: {all}"
            );
            assert!(
                !all.contains("note 0"),
                "{count} toast(s) at 30x10: and no toast: {all}"
            );
        }
    }

    #[test]
    fn a_long_chat_name_does_not_push_the_header_note_off_the_row() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: String::from("919800000001@s.whatsapp.net"),
            name: String::from("Meera with a name far too long for the thread header"),
            ephemeral_secs: 86_400,
            ..Default::default()
        });
        app.focus = Focus::Thread;

        let drawn = rows(&app, 64, 16);
        let header = drawn
            .iter()
            .find(|row| row.contains("Meera"))
            .unwrap_or_else(|| panic!("the header is on screen: {drawn:?}"));
        assert!(
            header.contains("disappearing 24h"),
            "the header's note stays on the row: {header:?}"
        );
        assert!(
            header.contains('…'),
            "and the name says it was cut: {header:?}"
        );
    }

    #[test]
    fn a_long_banner_is_cut_on_its_own_row() {
        let mut app = App::default();
        app.banner = Some(String::from(
            "the daemon speaks protocol 99 and this client 2: update one of them, then restart the daemon and this screen",
        ));
        let drawn = rows(&app, 64, 16);
        let banner_row = drawn
            .iter()
            .find(|row| row.contains("daemon speaks protocol"))
            .unwrap_or_else(|| panic!("the banner is on screen: {drawn:?}"));
        assert!(
            banner_row.contains('…'),
            "it says it was cut: {banner_row:?}"
        );
        assert!(
            !banner_row.contains("then restart"),
            "and the rest is not on the row: {banner_row:?}"
        );
    }

    #[test]
    fn a_long_status_line_keeps_the_clock_on_the_row() {
        let mut app = App::default();
        app.status = String::from(
            "taking a chat out of a label needs a route neither host has: the bridge can put a chat into a label and nothing more",
        );
        let drawn = rows(&app, 80, 24);
        let last = drawn.last().expect("a status row").clone();
        assert!(
            last.contains("am") || last.contains("pm"),
            "the clock stays on the row: {last:?}"
        );
        assert!(
            last.contains('…'),
            "and the sentence says it was cut: {last:?}"
        );
    }

    #[test]
    fn the_list_keeps_its_time_and_badge_at_the_narrowest_panel() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: "919999999998@s.whatsapp.net".into(),
            name: "Meera with a name far too long for the pane".into(),
            preview: Some("a message long enough that the preview has to be cut".into()),
            last_message_at: chrono::Local::now().timestamp_millis(),
            unread: true,
            unread_count: Some(7),
            ..Default::default()
        }];
        app.focus = Focus::List;

        let drawn = rows(&app, 64, 16);
        let name_row = drawn
            .iter()
            .find(|row| row.contains("Meera"))
            .unwrap_or_else(|| panic!("the name is on screen: {drawn:?}"));
        assert!(
            name_row.contains("am") || name_row.contains("pm"),
            "the time stays on the row: {name_row:?}"
        );
        let preview_row = drawn
            .iter()
            .find(|row| row.contains("a message long"))
            .unwrap_or_else(|| panic!("the preview is on screen: {drawn:?}"));
        assert!(
            preview_row.contains('7'),
            "the unread count stays on the row: {preview_row:?}"
        );
    }

    /// The rail, the list and the thread are three panes with a gutter between
    /// them, and at 64 columns - the narrowest the app draws - they are still
    /// three panes. The list gives up its width so the thread keeps the 34
    /// columns it needs, and the gutter column stays empty on every body row, so
    /// the list's text can never read as part of the thread's.
    /// The composer is 34 columns wide at the smallest screen and a message can
    /// be much longer than that. What is on screen is the end of it, because that
    /// is what was typed last: a box that showed the beginning would leave a
    /// person typing blind past the right edge. The hint line under the box stays
    /// where it is either way.
    #[test]
    fn the_composer_shows_the_end_of_a_long_message() {
        let mut app = app_with(1);
        app.focus = Focus::Composer;
        app.composer = format!("{}the last words", "filler ".repeat(20));
        app.composer_caret = app.composer.chars().count();

        // At 64 the box is one row tall, so what shows is the last wrapped line
        // of what was typed rather than the first; at the wider sizes it is
        // taller and still ends on the words typed last.
        for (width, height) in [(64u16, 16u16), (72, 20), (120, 40)] {
            let drawn = rows(&app, width, height);
            assert!(
                drawn.iter().any(|row| row.contains("last words")),
                "the end of the message is in the box at {width}x{height}: {drawn:?}"
            );
            assert!(
                drawn.iter().any(|row| row.contains("enter send")),
                "and the hint under it is still there at {width}x{height}: {drawn:?}"
            );
        }
    }

    /// A pasted link is one word and can be longer than the box. What is typed
    /// last is what a person needs to see, so the word is broken where the box
    /// ends rather than run past the edge and cut off by the terminal.
    #[test]
    fn a_word_wider_than_the_box_is_broken_rather_than_cut_off() {
        let mut app = app_with(1);
        app.focus = Focus::Composer;
        app.composer = format!("see https://example.com/{}the-end", "a".repeat(200));
        app.composer_caret = app.composer.chars().count();
        for (width, height) in [(64u16, 16u16), (72, 20), (120, 40)] {
            let drawn = rows(&app, width, height);
            assert!(
                drawn.iter().any(|row| row.contains("the-end")),
                "the end of a pasted link is on screen at {width}x{height}: {drawn:?}"
            );
        }
    }

    /// The same for a character that is two columns wide: counting characters
    /// rather than columns put twice the text on a line and pushed the end of
    /// it past the edge.
    #[test]
    fn a_line_of_wide_characters_stays_inside_the_box() {
        let mut app = app_with(1);
        app.focus = Focus::Composer;
        app.composer = format!("{}{}", "中".repeat(60), "終");
        app.composer_caret = app.composer.chars().count();
        for (width, height) in [(64u16, 16u16), (80, 24)] {
            let drawn = rows(&app, width, height);
            assert!(
                drawn.iter().any(|row| row.contains('終')),
                "the last wide character is on screen at {width}x{height}: {drawn:?}"
            );
        }
    }

    /// The caret sits in columns, not characters, so it lands after a wide
    /// character rather than inside it.
    #[test]
    fn the_caret_lands_after_a_wide_character() {
        fn cursor_of(app: &App, width: u16, height: u16) -> (u16, u16) {
            let mut terminal =
                Terminal::new(TestBackend::new(width, height)).expect("terminal");
            terminal.draw(|frame| draw(frame, app)).expect("draw");
            let at = terminal.backend().cursor_position();
            (at.x, at.y)
        }

        let mut app = app_with(2);
        app.focus = Focus::Composer;
        app.composer = "中".into();
        app.composer_caret = 0;
        let at_start = cursor_of(&app, 90, 30);
        app.composer_caret = 1;
        let at_end = cursor_of(&app, 90, 30);
        assert_eq!(at_start.1, at_end.1, "both are on the box's line");
        assert_eq!(
            at_end.0,
            at_start.0 + 2,
            "a wide character takes two columns"
        );
    }

    /// The empty list says which filter left it empty, and a label name can be
    /// longer than the panel. The sentence is cut to the panel with an
    /// ellipsis and stays centred, rather than running past the edge where the
    /// terminal clips it mid-word.
    #[test]
    fn a_long_label_name_does_not_run_off_the_list() {
        let mut app = app_with(2);
        app.labels = vec![joney_protocol::Label {
            id: "9".into(),
            name: "work 2026 clients and their invoices".into(),
            color: None,
        }];
        app.set_label_filter(Some("9".into()));
        assert!(app.visible_chats().is_empty(), "no chat carries that label");

        let panel: String = rows(&app, 90, 24)
            .iter()
            .map(|row| row.chars().skip(5).take(32).collect::<String>())
            .find(|row| row.contains("nothing in"))
            .expect("the empty list says which filter emptied it");
        assert!(
            panel.contains('…'),
            "a name too long for the panel is cut with an ellipsis: {panel:?}"
        );
        assert_eq!(
            panel.chars().count(),
            32,
            "and it is cut to the panel rather than past it: {panel:?}"
        );

        // A name that fits is centred instead, and nothing is cut.
        app.labels = vec![joney_protocol::Label {
            id: "9".into(),
            name: "work".into(),
            color: None,
        }];
        let short: String = rows(&app, 90, 24)
            .iter()
            .map(|row| row.chars().skip(5).take(32).collect::<String>())
            .find(|row| row.contains("nothing in"))
            .expect("still says which filter emptied it");
        assert!(
            short.starts_with("    "),
            "a name that fits is centred: {short:?}"
        );
        assert!(!short.contains('…'), "and nothing is cut: {short:?}");
    }

    #[test]
    fn the_panes_stay_apart_at_the_minimum_width() {
        let app = app_with(2);
        for (width, height) in [(64u16, 16u16), (72, 20), (80, 24)] {
            let area = Rect::new(0, 0, width, height);
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Length(5),
                    Constraint::Length(32),
                    Constraint::Length(1),
                    Constraint::Min(34),
                ])
                .split(area);
            assert_eq!(cols[0].width, 5, "the rail keeps its column at {width}");
            assert!(
                cols[3].width >= 34,
                "the thread keeps 34 columns at {width}, got {}",
                cols[3].width
            );
            assert!(
                cols[1].width <= 32,
                "the list never grows past 32 at {width}, got {}",
                cols[1].width
            );

            let drawn = rows(&app, width, height);
            let gutter = cols[2].x as usize;
            for (y, row) in drawn.iter().enumerate().take(height as usize - 1) {
                let cells: Vec<char> = row.chars().collect();
                let cell = cells.get(gutter).copied().unwrap_or(' ');
                assert!(
                    cell == ' ',
                    "row {y} at {width} has {:?} in the gutter column {gutter}: {row:?}",
                    cell
                );
            }
        }
    }

    #[test]
    fn a_terminal_below_the_minimum_says_so_and_above_it_draws_the_thread() {
        let mut app = app_with(2);
        // A photo as it arrives before its bytes do: the kind says image, the
        // media is not there yet, and the thread still has to draw a row for it.
        if let Some(open) = &mut app.open {
            let mut photo = message(9);
            photo.kind = MessageKind::Image;
            photo.text = None;
            open.messages.push(photo);
        }

        // Below the minimum the screen does not try: it says what it needs, with
        // the size it has, rather than drawing a broken layout.
        for (width, height) in [(40u16, 12u16), (63, 16), (64, 15)] {
            let drawn = rows(&app, width, height);
            let text = drawn.join(" ");
            assert!(
                text.contains("at least") && text.contains("Now"),
                "at {width}x{height} the screen says what it needs: {drawn:?}"
            );
        }

        // A narrow terminal is refused whatever its height: 40 columns is still
        // too narrow for the thread, however many rows there are, and the
        // sentence naming the size has to fit in 40 columns whole rather than
        // being cut off mid-word.
        for (width, height) in [(40u16, 24u16), (40, 40), (63, 40)] {
            let drawn = rows(&app, width, height);
            let text = drawn.join(" ");
            assert!(
                text.contains("at least 64x16")
                    && text.contains(&format!("Now {width}x{height}")),
                "at {width}x{height} the whole sentence is there: {drawn:?}"
            );
        }

        // A terminal too small to hold even that sentence draws something, and
        // does not fall over: what it shows is cut off, not broken.
        let tiny = rows(&app, 20, 8);
        assert!(
            tiny.iter().any(|row| !row.trim().is_empty()),
            "even 20x8 draws: {tiny:?}"
        );

        // At the minimum and above, the thread draws and its text is legible,
        // photo row and all.
        for (width, height) in [(64u16, 16u16), (80, 24), (120, 40)] {
            let drawn = rows(&app, width, height);
            assert!(
                drawn.iter().any(|row| row.contains("message 1")),
                "a message is legible at {width}x{height}: {drawn:?}"
            );
        }
    }

    #[test]
    fn a_reply_is_named_above_the_box_before_it_is_sent() {
        let mut app = app_with(2);
        app.reply_to = Some("m1".into());
        app.composer = "the answer".into();
        app.focus = Focus::Composer;
        let drawn = rows(&app, 90, 30);
        assert!(
            drawn
                .iter()
                .any(|row| row.contains('\u{21b3}') && row.contains("message 1")),
            "the quoted message is named above the box: {drawn:?}"
        );
        assert!(
            drawn.iter().any(|row| row.contains("the answer")),
            "the box still shows what is being typed: {drawn:?}"
        );

        // Without a reply there is no quote row, so nothing moves.
        app.reply_to = None;
        let plain = rows(&app, 90, 30);
        assert!(
            !plain.iter().any(|row| row.contains('\u{21b3}')),
            "no quote row without a reply: {plain:?}"
        );
    }

    #[test]
    fn a_photo_that_has_arrived_is_drawn_where_its_message_reserved_room() {
        let mut app = app_with(3);
        {
            let open = app.open.as_mut().expect("open");
            let message = &mut open.messages[1];
            message.kind = MessageKind::Image;
            message.text = Some("look".into());
            let mut media = joney_protocol::Media::default();
            media.kind = joney_protocol::MediaKind::Image;
            media.mime = "image/png".into();
            media.state = MediaState::Ready;
            media.local_path = Some("a.png".into());
            message.media = Some(media);
        }

        // Before the pixels arrive the rows are reserved and blank, and the line
        // above them says what they will be.
        let before = rows(&app, 90, 30);
        assert!(
            before.iter().any(|row| row.contains("[photo]")),
            "the photo line is on screen: {before:?}"
        );
        assert!(
            !before.iter().any(|row| row.contains('\u{2580}')),
            "no half blocks before a tile arrives"
        );

        // A 32x24 pixel red tile, which is what the daemon would answer with.
        let pixels: Vec<u8> = [255u8, 0, 0].repeat(32 * 24);
        let tile = crate::tile::Tile::from_rgb(&pixels, 32, 24).expect("a tile");
        app.tiles.borrow_mut().insert("a.png".to_string(), tile);

        let after = rows(&app, 90, 30);
        assert_eq!(before.len(), after.len(), "the frame is the same shape");
        assert!(
            after.iter().any(|row| row.contains('\u{2580}')),
            "the tile draws as half blocks: {after:?}"
        );

        let mut terminal = Terminal::new(TestBackend::new(90, 30)).expect("terminal");
        terminal.draw(|frame| draw(frame, &app)).expect("draw");
        let red = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .any(|cell| cell.fg == ratatui::style::Color::Rgb(255, 0, 0));
        assert!(red, "the tile's own colour reaches the buffer");
    }

    fn with_a_photo(count: usize) -> App {
        let mut app = app_with(count);
        let open = app.open.as_mut().expect("open");
        let message = &mut open.messages[0];
        message.kind = MessageKind::Image;
        let mut media = joney_protocol::Media::default();
        media.kind = joney_protocol::MediaKind::Image;
        media.state = MediaState::Ready;
        media.local_path = Some("a.png".into());
        message.media = Some(media);
        app
    }

    fn poll_message(question: &str, options: Vec<(&str, u32)>, mine: Vec<&str>, max: u32) -> Message {
        let mut message = Message::new("p1", "c@s.whatsapp.net", 5);
        message.sender_name = "Aarav".into();
        message.kind = MessageKind::Poll;
        message.poll = Some(joney_protocol::Poll {
            question: question.into(),
            options: options
                .into_iter()
                .map(|(name, votes)| joney_protocol::PollOption {
                    name: name.into(),
                    votes,
                    voters: None,
                })
                .collect(),
            max_answers: max,
            my_votes: mine.into_iter().map(|v| v.into()).collect(),
        });
        message
    }

    #[test]
    fn a_label_filter_narrows_the_list_and_says_so_when_it_empties_it() {
        use joney_protocol::{Chat, ChatKind, Label};
        let mut app = App::default();
        let mut work = Chat {
            jid: "a@s.whatsapp.net".into(),
            kind: ChatKind::Dm,
            name: "work chat".into(),
            last_message_at: 20,
            ..Default::default()
        };
        work.labels = vec!["1".into()];
        let family = Chat {
            jid: "b@s.whatsapp.net".into(),
            kind: ChatKind::Dm,
            name: "family chat".into(),
            last_message_at: 10,
            ..Default::default()
        };
        app.on_reply(Reply::ok(
            "1",
            joney_protocol::ChatList {
                chats: vec![work, family],
            },
        ));
        app.labels = vec![Label {
            id: "1".into(),
            name: "work".into(),
            color: None,
        }];

        assert_eq!(app.visible_chats().len(), 2);
        let both = rows(&app, 90, 24).join("\n");
        assert!(both.contains("work chat") && both.contains("family chat"), "{both}");

        app.set_label_filter(Some("1".into()));
        assert_eq!(app.visible_chats().len(), 1);
        assert_eq!(
            app.selected_chat().map(|c| c.jid.as_str()),
            Some("a@s.whatsapp.net"),
            "the selection follows the filtered list"
        );
        let narrowed = rows(&app, 90, 24).join("\n");
        assert!(narrowed.contains("work chat"), "{narrowed}");
        assert!(!narrowed.contains("family chat"), "{narrowed}");

        app.set_label_filter(Some("nobody".into()));
        assert!(app.visible_chats().is_empty());
        let empty = rows(&app, 90, 24).join("\n");
        assert!(
            empty.contains("nothing in") || empty.contains("no chats yet"),
            "an empty filter is not an empty account: {empty}"
        );

        app.set_label_filter(None);
        assert_eq!(app.visible_chats().len(), 2, "and clearing it brings them back");
    }

    #[test]
    fn the_poll_composer_line_reaches_the_status_bar() {
        let mut app = App::default();
        let compose = crate::poll_compose::PollCompose::new(
            String::from("9198@s.whatsapp.net"),
            String::from("Aarav"),
            String::from("local-1"),
        );
        app.status = compose.line();
        app.poll_compose = Some(compose);
        let frame = rows(&app, 90, 24).join("\n");
        assert!(
            frame.contains("poll to Aarav"),
            "the composer says which chat the poll goes to: {frame}"
        );
        assert!(
            frame.contains("question"),
            "and which step is up: {frame}"
        );
    }

    #[test]
    fn a_poll_is_drawn_as_a_question_with_its_options_and_counts() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Aarav".into(),
            messages: vec![poll_message(
                "where do we eat",
                vec![("the thai place", 3), ("the noodle bar", 1)],
                vec!["the thai place"],
                1,
            )],
            ..Default::default()
        });
        app.focus = Focus::Thread;
        let frame = rows(&app, 90, 24).join("\n");
        assert!(frame.contains("where do we eat"), "{frame}");
        assert!(frame.contains("the thai place"), "{frame}");
        assert!(frame.contains("3 (75%)"), "the share of the votes: {frame}");
        assert!(frame.contains("1 (25%)"), "{frame}");
        assert!(frame.contains('●'), "the option this account chose: {frame}");
        assert!(frame.contains('○'), "and one it did not: {frame}");
        assert!(
            !frame.contains("[poll]"),
            "a poll is not a placeholder any more: {frame}"
        );
    }

    #[test]
    fn a_poll_with_no_votes_says_so_and_a_multi_answer_poll_says_how_many() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Aarav".into(),
            messages: vec![poll_message(
                "pick two",
                vec![("one", 0), ("two", 0), ("three", 0)],
                Vec::new(),
                2,
            )],
            ..Default::default()
        });
        app.focus = Focus::Thread;
        let frame = rows(&app, 90, 24).join("\n");
        assert!(frame.contains("no votes yet"), "{frame}");
        assert!(
            !frame.contains("(0%)"),
            "no percentage before any vote: {frame}"
        );
        assert!(frame.contains("pick up to 2"), "{frame}");
    }

    #[test]
    fn a_poll_this_account_answered_does_not_claim_nobody_voted() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Aarav".into(),
            messages: vec![poll_message(
                "where do we eat",
                vec![("the thai place", 0), ("the noodle bar", 0)],
                vec!["the thai place"],
                1,
            )],
            ..Default::default()
        });
        app.focus = Focus::Thread;
        let frame = rows(&app, 90, 24).join("\n");
        assert!(
            frame.contains('\u{25cf}'),
            "the option this account picked is marked: {frame}"
        );
        assert!(
            !frame.contains("no votes yet"),
            "an answer this account gave is a vote, so the card must not say nobody voted: {frame}"
        );
        assert!(
            frame.contains("not the counts"),
            "and it says why no tally is shown: {frame}"
        );
    }

    #[test]
    fn a_poll_whose_options_have_not_arrived_says_that() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Aarav".into(),
            messages: vec![poll_message("where do we eat", Vec::new(), Vec::new(), 1)],
            ..Default::default()
        });
        app.focus = Focus::Thread;
        let frame = rows(&app, 90, 24).join("\n");
        assert!(frame.contains("where do we eat"), "{frame}");
        assert!(frame.contains("options have not arrived"), "{frame}");
    }

    #[test]
    fn the_cursor_starts_on_the_newest_message_and_moves_one_message_at_a_time() {
        let mut app = app_with(3);
        app.after_draw();
        assert_eq!(app.cursor.as_deref(), Some("m2"), "the newest message");
        app.cursor_older();
        assert_eq!(app.cursor.as_deref(), Some("m1"));
        app.cursor_older();
        app.cursor_older();
        assert_eq!(app.cursor.as_deref(), Some("m0"), "it stops at the oldest");
        app.cursor_newer();
        assert_eq!(app.cursor.as_deref(), Some("m1"));
    }

    #[test]
    fn s_stars_the_message_under_the_cursor_and_clears_it_again() {
        let mut app = app_with(3);
        app.after_draw();
        app.cursor_older();
        match app.toggle_star() {
            Outcome::Send(Command::Star {
                chat_jid,
                message_id,
                on,
            }) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net");
                assert_eq!(message_id, "m1");
                assert!(on, "it was not starred, so this stars it");
            }
            _ => panic!("s in a thread must send a star command"),
        }
        if let Some(open) = &mut app.open {
            if let Some(message) = open.messages.iter_mut().find(|m| m.id == "m1") {
                message.starred = true;
            }
        }
        match app.toggle_star() {
            Outcome::Send(Command::Star { on, .. }) => assert!(!on),
            _ => panic!("the second press must send a star command"),
        }
    }

    #[test]
    fn the_window_follows_the_cursor_to_a_message_above_it() {
        // More messages than a short pane can hold, and the cursor put on the
        // oldest one: the window has to come to it.
        let mut app = app_with(40);
        app.after_draw();
        let newest = rows(&app, 90, 24);
        assert!(
            !newest.iter().any(|row| row.contains("message 0")),
            "the oldest message starts out of sight: {newest:?}"
        );

        app.cursor = Some("m0".into());
        app.cursor_moved = true;
        let frame = rows(&app, 90, 24);
        assert!(
            frame.iter().any(|row| row.contains('▸')),
            "the cursor came into view: {frame:?}"
        );
        assert!(
            frame.iter().any(|row| row.contains("message 0")),
            "and so did the message it is on: {frame:?}"
        );
    }

    #[test]
    fn a_long_sender_name_leaves_the_time_on_the_line() {
        let mut app = App::default();
        let mut message = Message::new("m1", "c@s.whatsapp.net", 1_700_000_000_000);
        message.sender_name =
            String::from("Somebody with an extremely long display name that would never fit");
        message.text = Some(String::from("hello"));
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "a group".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.focus = Focus::Thread;

        let frame = rows(&app, 64, 24).join("\n");
        assert!(
            frame.contains("…"),
            "the name is cut rather than running on: {frame}"
        );
        assert!(
            frame.contains("am") || frame.contains("pm"),
            "and the time is still on the line: {frame}"
        );
        assert!(
            !frame.contains("would never fit"),
            "the end of the name is not on screen: {frame}"
        );
    }

    /// The chat list has one row per chat and a narrow column to say when it
    /// last spoke, so a week-old conversation and a two-minute-old one must not
    /// read the same. This frame is the narrowest screen the app draws.
    #[test]
    fn a_chat_row_says_how_long_ago_it_spoke_at_the_narrowest_screen() {
        let now = chrono::Local::now().timestamp_millis();
        let day = 86_400_000i64;
        let chat = |name: &str, days_ago: i64| joney_protocol::Chat {
            jid: format!("{name}@s.whatsapp.net"),
            name: name.to_string(),
            preview: Some(format!("the last thing {name} said")),
            last_message_at: now - days_ago * day,
            ..Default::default()
        };
        let mut app = App::default();
        app.chats = vec![
            chat("Meera", 0),
            chat("Ravi", 1),
            chat("Kabir", 40),
            chat("Sana", 400),
        ];
        app.focus = Focus::List;
        let rows = rows(&app, 64, 16);
        for row in &rows {
            println!("{row}");
        }
        let row_of = |name: &str| {
            rows.iter()
                .find(|row| row.contains(name))
                .unwrap_or_else(|| panic!("{name}'s row is on screen: {rows:#?}"))
                .clone()
        };
        let today = row_of("Meera");
        assert!(
            today.contains(" am") || today.contains(" pm"),
            "today is the clock: {today}"
        );
        assert!(row_of("Ravi").contains("Yesterday"), "yesterday says so");
        let this_year = (chrono::Local::now().date_naive() - chrono::Duration::days(40))
            .format("%d/%m")
            .to_string();
        assert!(
            row_of("Kabir").contains(&this_year),
            "an older day this year is the date: {}",
            row_of("Kabir")
        );
        let older = (chrono::Local::now().date_naive() - chrono::Duration::days(400))
            .format("%d/%m/%y")
            .to_string();
        assert!(
            row_of("Sana").contains(&older),
            "another year keeps its year: {}",
            row_of("Sana")
        );
        // The narrow column is what makes this hard: the label must not push the
        // name off the row.
        for name in ["Meera", "Ravi", "Kabir", "Sana"] {
            assert!(
                row_of(name).contains(name),
                "the name is still on the row: {}",
                row_of(name)
            );
        }
        // And the four labels end on one column, or the list reads as if it had
        // been typed by hand. Columns, not bytes: the rail glyph is one cell but
        // three bytes while "#" is one of each, which is what made four aligned
        // rows read as 32, 32, 30 and 32.
        let ends: Vec<usize> = [
            ("Meera", crate::app::chat_time(now, now)),
            ("Ravi", String::from("Yesterday")),
            ("Kabir", this_year),
            ("Sana", older),
        ]
        .iter()
        .map(|(name, label)| {
            let row = row_of(name);
            row.find(label.as_str())
                // The slice, not `chars().take(at)`: `at` is a byte offset, and
                // taking that many characters ran past the label on rows whose
                // rail glyph is three bytes.
                .map(|at| row[..at].chars().count() + label.chars().count())
                .unwrap_or_else(|| panic!("{label} on {name}'s row: {row}"))
        })
        .collect();
        assert!(
            ends.windows(2).all(|pair| pair[0] == pair[1]),
            "the times end in one column: {ends:?}"
        );
    }

    /// A muted chat looked exactly like an unmuted one inside the thread: the
    /// list row said "muted" and the header above the messages said nothing, so
    /// the one screen where a person wonders why nothing arrives was the screen
    /// that did not say why.
    /// A chat with nothing in it drew a blank pane, which reads as a client that
    /// has failed to load. Loading and empty are different states and the app
    /// knows which one it is in, so the frame says which.
    /// A thread whose history is longer than what the store has handed over says
    /// so at the top of what is loaded, and only there: a note that stayed on
    /// screen at the newest message would be a claim about the wrong place.
    /// A channel's history is posts. Calling them messages on screen tells the
    /// reader about a different thing than the one they are scrolling.
    /// A one-to-one chat repeated the sender's name above every message, which
    /// WhatsApp Web does not do: the name is the same on every row and the header
    /// already carries it, and the row it costs is one of the few at 64x16. A
    /// group keeps the name, because there it says who spoke.
    /// A run of messages from one person is named once, at its start, and the next
    /// person's first message is named again. Repeating the name on every row of
    /// the run costs a row each time to say what the row above already said.
    /// A message can start a day, start a run of its own person's messages, and be
    /// the first unread one, all at once. The rows above it then stack in one
    /// order: where the reading left off, which day it is, who is speaking.
    /// Reading back in a busy chat is the one time a new message must not move the
    /// screen. Scrolling by hand moves the view and leaves the cursor where it
    /// was, so a rule that reads only the cursor thinks the reader is at the
    /// bottom and drags them down to every arriving line.
    #[test]
    fn a_message_that_arrives_while_reading_up_does_not_drag_the_view_down() {
        let mut app = app_with(40);
        app.after_draw();
        app.focus = Focus::Thread;
        for _ in 0..8 {
            app.on_up();
        }
        app.after_draw();
        let scrolled = rows(&app, 90, 24);
        assert!(
            !scrolled.iter().any(|row| row.contains("message 39")),
            "the reader is reading further up: {scrolled:#?}"
        );

        let mut next = message(40);
        next.text = Some(String::from("message 40"));
        app.on_event(joney_protocol::Event::MessageNew { message: next });
        app.after_draw();
        let frame = rows(&app, 90, 24);
        for row in &frame {
            println!("{row}");
        }
        assert!(
            !frame.iter().any(|row| row.contains("message 40")),
            "the view stayed where the reader put it: {frame:#?}"
        );
        assert!(
            frame.iter().any(|row| row.contains("1 new below")),
            "and the header says one arrived below: {frame:#?}"
        );
    }

    #[test]
    fn the_rows_above_a_message_stack_in_one_order() {
        let mut first = Message::new("m1", "1203630@g.us", 1_700_000_000_000);
        first.sender_name = "Meera".into();
        first.text = Some("the day before".into());
        let mut second = Message::new("m2", "1203630@g.us", 1_700_000_000_000 + 86_400_000);
        second.sender_name = "Rahul".into();
        second.text = Some("the next day, from somebody else".into());
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "1203630@g.us".into(),
            name: "the group".into(),
            messages: vec![first, second],
            unread_from: Some(String::from("m2")),
            ..Default::default()
        });
        app.focus = Focus::Thread;

        let frame = rows(&app, 64, 16);
        for row in &frame {
            println!("{row}");
        }
        let at = |needle: &str| {
            frame
                .iter()
                .position(|row| row.contains(needle))
                .unwrap_or_else(|| panic!("the frame does not show {needle:?}: {frame:#?}"))
        };
        let unread = at("unread messages");
        let day = at("16/11/2023");
        let who = at("Rahul");
        let said = at("the next day, from somebody else");
        assert!(
            unread < day && day < who && who < said,
            "where the reading left off, then the day, then who is speaking, then the words: \
             {unread} {day} {who} {said}"
        );
        assert_eq!(
            frame.iter().filter(|row| row.contains("unread messages")).count(),
            1,
            "and the divider is drawn once: {frame:#?}"
        );
    }

    #[test]
    fn a_group_names_a_run_of_messages_once() {
        let mut app = App::default();
        let mut first = Message::new("m1", "1203630@g.us", 1_700_000_000_000);
        first.sender_name = "Meera".into();
        first.text = Some("the first thing".into());
        let mut second = Message::new("m2", "1203630@g.us", 1_700_000_001_000);
        second.sender_name = "Meera".into();
        second.text = Some("and another".into());
        let mut third = Message::new("m3", "1203630@g.us", 1_700_000_002_000);
        third.sender_name = "Rahul".into();
        third.text = Some("something from me".into());
        let mut mine = Message::new("m4", "1203630@g.us", 1_700_000_003_000);
        mine.from_me = true;
        mine.sender_name = "Aarav".into();
        mine.text = Some("what I said".into());
        app.open = Some(OpenChat {
            jid: "1203630@g.us".into(),
            name: "the group".into(),
            messages: vec![first, second, third, mine],
            ..Default::default()
        });
        app.focus = Focus::Thread;

        // Tall enough for every message in the window: a run that scrolled off the
        // top would be a test of nothing.
        let frame = rows(&app, 90, 24);
        for row in &frame {
            println!("{row}");
        }
        let named = |who: &str| frame.iter().filter(|row| row.contains(who)).count();
        assert_eq!(named("Meera"), 1, "the run is named once: {frame:#?}");
        assert_eq!(named("Rahul"), 1, "and the next person is named: {frame:#?}");
        assert!(
            frame.iter().any(|row| row.contains("and another")),
            "the second message of the run is still drawn: {frame:#?}"
        );
        assert_eq!(
            named("Aarav"),
            0,
            "an own message carries no name of its own: {frame:#?}"
        );
        assert!(
            frame.iter().any(|row| row.contains("what I said")),
            "and is drawn: {frame:#?}"
        );
    }

    #[test]
    fn a_one_to_one_thread_does_not_repeat_the_name_on_every_message() {
        let app = app_with(2);
        let direct = rows(&app, 64, 16);
        for row in &direct {
            println!("{row}");
        }
        assert!(
            !direct.iter().any(|row| row.contains("Aarav  3:43")),
            "no name row above a message in a one-to-one chat: {direct:#?}"
        );
        assert!(
            direct.iter().any(|row| row.contains("3:43")),
            "the time is still on every message: {direct:#?}"
        );
        assert!(
            direct.iter().any(|row| row.contains("message 1")),
            "and the messages are there: {direct:#?}"
        );

        let mut group = app_with(2);
        group.open.as_mut().expect("open").jid = String::from("1203630@g.us");
        let in_group = rows(&group, 64, 16);
        for row in &in_group {
            println!("{row}");
        }
        assert!(
            in_group.iter().any(|row| row.contains("Aarav  3:43")),
            "a group keeps the name of who spoke: {in_group:#?}"
        );
    }

    #[test]
    fn a_channel_frame_calls_the_history_above_it_posts() {
        let mut app = app_with(30);
        {
            let open = app.open.as_mut().expect("open");
            open.jid = String::from("1203630@newsletter");
            open.has_more = true;
        }
        {
            let mut view = app.view.borrow_mut();
            view.from_bottom = 10_000;
            view.anchor = None;
        }
        let top = rows(&app, 64, 16);
        for row in &top {
            println!("{row}");
        }
        assert!(
            top.iter().any(|row| row.contains("older posts above")),
            "a channel says posts above it: {top:#?}"
        );
        assert!(
            !top.iter().any(|row| row.contains("older messages above")),
            "and not messages: {top:#?}"
        );
    }

    #[test]
    fn a_thread_frame_says_when_there_is_more_history_above() {
        let mut app = app_with(30);
        app.open.as_mut().expect("open").has_more = true;
        let bottom = rows(&app, 64, 16);
        assert!(
            !bottom.iter().any(|row| row.contains("older messages above")),
            "at the newest message the note is not on screen: {bottom:#?}"
        );

        {
            let mut view = app.view.borrow_mut();
            view.from_bottom = 10_000;
            view.anchor = None;
        }
        let top = rows(&app, 64, 16);
        for row in &top {
            println!("{row}");
        }
        assert!(
            top.iter().any(|row| row.contains("older messages above")),
            "at the top of the history the note says there is more above: {top:#?}"
        );

        // A chat whose whole history is loaded has nothing to say.
        let mut app = app_with(30);
        app.open.as_mut().expect("open").has_more = false;
        {
            let mut view = app.view.borrow_mut();
            view.from_bottom = 10_000;
            view.anchor = None;
        }
        let top = rows(&app, 64, 16);
        assert!(
            !top.iter().any(|row| row.contains("older messages above")),
            "a chat with no more history does not say there is: {top:#?}"
        );
    }

    #[test]
    fn a_thread_frame_says_whether_it_is_loading_or_empty() {
        let mut app = app_with_an_open_chat();
        app.open.as_mut().expect("open").loading = true;
        let loading = rows(&app, 64, 16);
        for row in &loading {
            println!("{row}");
        }
        assert!(
            loading.iter().any(|row| row.contains("loading messages")),
            "a page that has not arrived says so: {loading:#?}"
        );

        let app = app_with_an_open_chat();
        let empty = rows(&app, 64, 16);
        for row in &empty {
            println!("{row}");
        }
        assert!(
            empty.iter().any(|row| row.contains("no messages here yet")),
            "an empty chat says it is empty: {empty:#?}"
        );
        assert!(
            !empty.iter().any(|row| row.contains("loading messages")),
            "and does not claim to be loading: {empty:#?}"
        );

        // A chat with messages says neither.
        let app = app_with(2);
        let full = rows(&app, 64, 16);
        assert!(
            !full.iter().any(|row| row.contains("no messages here yet")),
            "a chat with messages is not called empty: {full:#?}"
        );
    }

    /// A status broadcast is not an empty conversation. The thread used to say
    /// "no messages here yet" there, which reads as a chat nobody has written in
    /// rather than a thing a linked device is never given.
    #[test]
    fn a_status_broadcast_says_why_it_is_empty() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: String::from("status@broadcast"),
            name: String::from("Status"),
            ..Default::default()
        });
        app.focus = Focus::Thread;
        // Wide enough that neither the reason nor the key line is cut off: at 64
        // columns the thread pane is about a third of that.
        let frame = rows(&app, 96, 18);
        for row in &frame {
            println!("{row}");
        }
        assert!(
            frame
                .iter()
                .any(|row| row.contains("not given other people's statuses")),
            "the reason is on screen: {frame:#?}"
        );
        assert!(
            !frame.iter().any(|row| row.contains("no messages here yet")),
            "and it is not called an empty chat: {frame:#?}"
        );
        assert!(
            frame.iter().any(|row| row.contains("ctrl-t posts yours")),
            "the box points at the one thing that works: {frame:#?}"
        );
        assert!(
            !frame.iter().any(|row| row.contains("enter send")),
            "and does not claim enter sends here: {frame:#?}"
        );
    }

    /// A channel post says how far it went, and says nothing when WhatsApp
    /// reported nothing: a zero view count is what everyone but an admin sees.
    #[test]
    fn a_channel_post_says_its_views_and_forwards() {
        let mut app = app_with(1);
        app.open.as_mut().expect("open").jid = String::from("1203630@newsletter");
        {
            let message = &mut app.open.as_mut().expect("open").messages[0];
            message.views = Some(42);
            message.forwards = Some(1);
        }
        let frame = rows(&app, 96, 18);
        for row in &frame {
            println!("{row}");
        }
        assert!(
            frame.iter().any(|row| row.contains("42 views · 1 forward")),
            "the numbers sit under the post: {frame:#?}"
        );

        // A zero is not a fact about a post: WhatsApp reports views only to a
        // channel's admins, so nothing is drawn rather than a row of zeros.
        let mut app = app_with(1);
        {
            let message = &mut app.open.as_mut().expect("open").messages[0];
            message.views = Some(0);
            message.forwards = None;
        }
        let quiet = rows(&app, 96, 18);
        assert!(
            !quiet.iter().any(|row| row.contains("view")),
            "a zero is not claimed: {quiet:#?}"
        );
    }

    /// Five cards have tests of their own that assert without printing. This
    /// prints them, so the frame pass can read what the spec says about them
    /// rather than trusting a passing assertion.
    #[test]
    fn the_cards_that_assert_without_printing_also_print() {
        let mut app = App::default();
        app.settings = Some(crate::settings::Settings::loading());
        for row in &rows(&app, 80, 24) {
            println!("SETTINGS {row}");
        }

        let mut app = App::default();
        app.diagnostics = Some(crate::diagnostics::Diagnostics::loading());
        for row in &rows(&app, 80, 24) {
            println!("DIAGNOSTICS {row}");
        }

        let mut app = App::default();
        app.jump = Some(crate::jump::JumpToDate::new());
        for row in &rows(&app, 80, 24) {
            println!("JUMP {row}");
        }

        let mut app = App::default();
        app.disappearing = Some(crate::disappearing::DisappearingPicker::new(
            String::from("a@s.whatsapp.net"),
            String::from("Meera"),
            Some(1_700_000_000_000),
        ));
        for row in &rows(&app, 80, 24) {
            println!("DISAPPEARING {row}");
        }

        let mut app = App::default();
        app.react = Some(crate::react::ReactPicker::new(String::from("m1")));
        for row in &rows(&app, 80, 24) {
            println!("REACT {row}");
        }
    }

    /// An own message says how far it got once. The thread drew the tick at the
    /// end of the head row and then again on a row of its own, so a reader saw it
    /// twice and the index counted a row nobody needed.
    #[test]
    fn an_own_message_shows_its_tick_once() {
        let mut app = app_with(1);
        {
            let message = &mut app.open.as_mut().expect("open").messages[0];
            message.from_me = true;
            message.sender_name = String::from("Aarav");
            message.ack = Ack::Read;
        }
        let frame = rows(&app, 96, 18);
        for row in &frame {
            println!("{row}");
        }
        let ticks = frame.iter().filter(|row| row.contains('✓')).count();
        assert_eq!(ticks, 1, "one tick, not two: {frame:#?}");
    }

    /// The find line takes the divider's row and says which match the cursor is
    /// on. It does not move the thread: the same row is used, so nothing below it
    /// shifts and the index measures the messages it measured before.
    #[test]
    fn the_find_line_says_which_match_the_cursor_is_on() {
        let mut app = app_with(3);
        let ids: Vec<String> = app
            .open
            .as_ref()
            .expect("open")
            .messages
            .iter()
            .map(|message| message.id.clone())
            .collect();
        let mut find = crate::app::ThreadFind::default();
        find.query = String::from("message");
        find.ids = ids;
        find.at = 1;
        app.thread_find = Some(find);
        let frame = rows(&app, 96, 18);
        for row in &frame {
            println!("{row}");
        }
        assert!(
            frame.iter().any(|row| row.contains("find · message")),
            "the line names the query: {frame:#?}"
        );
        assert!(
            frame.iter().any(|row| row.contains("2 of 3")),
            "and which match the cursor is on: {frame:#?}"
        );
        assert!(
            frame.iter().any(|row| row.contains("enter next")),
            "and the keys that move: {frame:#?}"
        );

        // No words, no search: the line says how to leave rather than claiming a
        // count of nothing.
        let mut app = app_with(3);
        app.thread_find = Some(crate::app::ThreadFind::default());
        let empty = rows(&app, 96, 18);
        assert!(
            empty.iter().any(|row| row.contains("esc closes")),
            "an empty find line says how to close it: {empty:#?}"
        );
        assert!(
            !empty.iter().any(|row| row.contains("no matches")),
            "and does not claim there are none before asking: {empty:#?}"
        );
    }

    #[test]
    fn a_thread_frame_says_when_the_chat_is_muted() {
        let now = chrono::Utc::now().timestamp_millis();
        let mut app = app_with(2);
        app.open.as_mut().expect("open").muted_until = Some(now + 3_600_000);
        let frame = rows(&app, 64, 16);
        for row in &frame {
            println!("{row}");
        }
        assert!(
            frame.iter().take(2).any(|row| row.contains("muted")),
            "the header says the chat is muted: {frame:#?}"
        );
        assert!(
            frame.iter().take(2).any(|row| row.contains("Aarav")),
            "and the name is still on that row: {frame:#?}"
        );

        // A mute that has run out is not a mute, and the header stops saying so.
        let mut app = app_with(2);
        app.open.as_mut().expect("open").muted_until = Some(now - 3_600_000);
        let quiet = rows(&app, 64, 16);
        assert!(
            !quiet.iter().any(|row| row.contains("muted")),
            "a mute that ended is not drawn: {quiet:#?}"
        );
    }

    /// The list is a window over the chats, and a window whose top row is a chat
    /// reads as the top of the list. The row that says there are chats above is
    /// drawn only while there are, and the chat under the cursor stays on screen
    /// while it is.
    #[test]
    fn a_chat_list_frame_says_when_there_are_chats_above() {
        let chat = |i: usize| joney_protocol::Chat {
            jid: format!("{i}@s.whatsapp.net"),
            name: format!("chat {i}"),
            preview: Some(format!("the last thing {i} said")),
            last_message_at: 1_700_000_000_000 - i as i64,
            ..Default::default()
        };
        let mut app = App::default();
        app.chats = (0..20).map(chat).collect();
        app.focus = Focus::List;

        let top = rows(&app, 64, 16);
        for row in &top {
            println!("{row}");
        }
        assert!(
            !top.iter().any(|row| row.contains("more chats above")),
            "at the top of the list there is nothing above it: {top:#?}"
        );

        // Walk the cursor down past the first page.
        for _ in 0..12 {
            app.on_down();
        }
        let scrolled = rows(&app, 64, 16);
        for row in &scrolled {
            println!("{row}");
        }
        assert!(
            scrolled.iter().any(|row| row.contains("more chats above")),
            "with chats off the top the pane says so: {scrolled:#?}"
        );
        let selected = format!("chat {}", app.selected);
        assert!(
            scrolled.iter().any(|row| row.contains(&selected)),
            "and the chat under the cursor is still on screen: {scrolled:#?}"
        );
        // Every chat in the window is drawn whole, preview and all: the note costs
        // a row, not the last row of the last chat.
        let last = app.selected;
        assert!(
            scrolled
                .iter()
                .any(|row| row.contains(&format!("the last thing {last}"))),
            "the last chat's preview is on screen too: {scrolled:#?}"
        );
        // And the bottom of the pane says there are chats below it, which the
        // last chat's row would otherwise deny.
        assert!(
            scrolled.iter().any(|row| row.contains("more chats below")),
            "with chats under the pane the pane says so: {scrolled:#?}"
        );

        // At the end of the list there is nothing below, and the note goes.
        while app.selected + 1 < app.visible_chats().len() {
            app.on_down();
        }
        let end = rows(&app, 64, 16);
        assert!(
            !end.iter().any(|row| row.contains("more chats below")),
            "at the end of the list nothing is claimed below it: {end:#?}"
        );
        assert!(
            end.iter().any(|row| row.contains("more chats above")),
            "and the chats above are still named: {end:#?}"
        );
    }

    #[test]
    fn a_chat_with_a_draft_says_so_instead_of_its_newest_message() {
        let mut app = App::default();
        app.chats = vec![
            joney_protocol::Chat {
                jid: "a@s.whatsapp.net".into(),
                name: "Meera".into(),
                preview: Some("the newest thing she said".into()),
                last_message_at: chrono::Local::now().timestamp_millis(),
                draft: Some("half a thought".into()),
                ..Default::default()
            },
            joney_protocol::Chat {
                jid: "b@s.whatsapp.net".into(),
                name: "Ravi".into(),
                preview: Some("the newest thing he said".into()),
                last_message_at: chrono::Local::now().timestamp_millis() - 60_000,
                ..Default::default()
            },
        ];
        app.focus = Focus::List;

        let frame = rows(&app, 70, 24).join("\n");
        assert!(
            frame.contains("Draft: half a thought"),
            "the chat with words waiting says so: {frame}"
        );
        assert!(
            !frame.contains("the newest thing she said"),
            "and not the message underneath: {frame}"
        );
        assert!(
            frame.contains("the newest thing he said"),
            "a chat with no draft shows its message: {frame}"
        );
    }

    #[test]
    fn a_muted_chat_says_so_and_an_expired_mute_does_not() {
        let mut app = App::default();
        let now = chrono::Local::now().timestamp_millis();
        app.chats = vec![
            joney_protocol::Chat {
                jid: "919999999998@s.whatsapp.net".into(),
                name: "Quiet".into(),
                preview: Some("a line nobody should be nudged about".into()),
                last_message_at: now,
                unread: true,
                unread_count: Some(4),
                muted_until: Some(i64::MAX / 2),
                ..Default::default()
            },
            joney_protocol::Chat {
                jid: "919999999999@s.whatsapp.net".into(),
                name: "Loud".into(),
                preview: Some("say something".into()),
                last_message_at: now - 60_000,
                unread: true,
                unread_count: Some(1),
                // A mute that ran out an hour ago is not a mute any more.
                muted_until: Some(now - 3_600_000),
                ..Default::default()
            },
        ];
        app.focus = Focus::List;

        let frame = rows(&app, 64, 24).join("\n");
        assert!(
            frame.contains("muted"),
            "the muted chat says so: {frame}"
        );
        let muted_row = frame
            .lines()
            .find(|row| row.contains("muted"))
            .unwrap_or_default()
            .to_string();
        assert!(
            muted_row.contains('4'),
            "and the row it is on keeps its count: {muted_row:?}"
        );
        assert!(
            frame.matches("muted").count() == 1,
            "an expired mute leaves no mark: {frame}"
        );
    }

    #[test]
    fn an_own_message_says_how_far_it_got() {
        let mut app = App::default();
        let mut mine = Message::new("m1", "c@s.whatsapp.net", 1_700_000_000_000);
        mine.from_me = true;
        mine.sender_name = "Aarav".into();
        mine.text = Some("on my way".into());
        mine.ack = joney_protocol::Ack::Read;
        let mut theirs = Message::new("m2", "c@s.whatsapp.net", 1_700_000_001_000);
        theirs.sender_name = "Rahul".into();
        theirs.text = Some("see you there".into());
        theirs.ack = joney_protocol::Ack::Read;
        app.open = Some(OpenChat {
            // A group, because this test reads the line that names the sender of
            // each message: a one-to-one chat draws only the time.
            jid: "1203630@g.us".into(),
            name: "The chat".into(),
            messages: vec![mine, theirs],
            ..Default::default()
        });
        app.focus = Focus::Thread;

        let frame = rows(&app, 90, 30);
        let said = frame
            .iter()
            .position(|row| row.contains("on my way"))
            .expect("the own message is drawn");
        let own = &frame[said - 1];
        assert!(
            own.contains('✓'),
            "an own message says how far it got: {own:?}"
        );
        assert!(
            !own.contains("Aarav"),
            "and carries no name of its own, the tick says whose it is: {own:?}"
        );
        let their = frame
            .iter()
            .find(|row| row.contains("Rahul"))
            .expect("their message's line is drawn");
        assert!(
            !their.contains("✓"),
            "and somebody else's message carries no tick: {their:?}"
        );

        // A played voice note says so on the same line rather than looking like
        // a message that was only read.
        if let Some(open) = app.open.as_mut() {
            open.messages[0].kind = MessageKind::Voice;
            open.messages[0].ack = joney_protocol::Ack::Played;
        }
        let frame = rows(&app, 90, 30);
        // Found by the note's own mark: an own message draws no name to look for.
        let own = frame
            .iter()
            .find(|row| row.contains('♪'))
            .expect("the played note's line is drawn");
        assert!(
            own.contains("✓✓♪"),
            "a played voice note says so: {own:?}"
        );
    }

    #[test]
    fn a_call_and_a_banner_together_still_leave_the_panes_at_the_minimum_width() {
        let mut app = App::default();
        app.banner = Some(String::from("offline"));
        app.call = Some(crate::app::IncomingCall {
            call_id: String::from("c1"),
            who: String::from("Meera"),
            at: std::time::Instant::now(),
        });

        // 64x16 is the smallest screen the UI draws. Two notice rows come out of
        // it, and the panes and the status bar still have to fit under them.
        let frame = rows(&app, 64, 16);
        assert_eq!(frame.len(), 16, "the screen is the screen");
        let drawn = frame.join("\n");
        assert!(drawn.contains("Meera is calling"), "{drawn}");
        assert!(drawn.contains("offline"), "{drawn}");
        assert!(
            drawn.contains("pick a chat"),
            "the panes are drawn under the two lines: {drawn}"
        );
        let last = frame.last().expect("a last row");
        assert!(
            !last.trim().is_empty(),
            "and the status bar is the last row, not pushed off: {drawn}"
        );
    }

    #[test]
    fn a_reply_to_a_photo_with_no_words_says_what_is_being_answered() {
        let mut app = App::default();
        let mut photo = Message::new("m1", "c@s.whatsapp.net", 1);
        photo.kind = MessageKind::Image;
        photo.sender_name = String::from("Meera");
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![photo],
            ..Default::default()
        });
        app.reply_to = Some(String::from("m1"));
        app.focus = Focus::Composer;

        let frame = rows(&app, 90, 30);
        let quote = frame
            .iter()
            .find(|row| row.contains('\u{21b3}'))
            .expect("the quote line is drawn");
        assert!(quote.contains("Meera"), "{quote}");
        assert!(quote.contains("[photo]"), "and says what it is: {quote}");
    }

    #[test]
    fn a_cut_with_no_room_draws_nothing() {
        assert_eq!(truncate("hello", 0), "");
        assert_eq!(truncate("hello", 1), "\u{2026}");
        assert_eq!(truncate("hello", 3), "he\u{2026}");
    }

    #[test]
    fn a_picture_with_no_words_says_only_what_it_is() {
        let mut photo = Message::new("m1", "c@s.whatsapp.net", 1);
        photo.kind = MessageKind::Image;
        assert_eq!(body_text(&photo), "[photo]", "no trailing space to draw");
        photo.text = Some(String::from("the sea"));
        assert_eq!(body_text(&photo), "[photo] the sea");

        // Words that are only space are not words.
        photo.text = Some(String::from("   "));
        assert_eq!(body_text(&photo), "[photo]");

        let mut video = Message::new("m2", "c@s.whatsapp.net", 1);
        video.kind = MessageKind::Video;
        assert_eq!(body_text(&video), "[video]");
        video.text = Some(String::from("look"));
        assert_eq!(body_text(&video), "[video] look");

        // A poll whose question never arrived says what it is rather than
        // "[poll] " with nothing after it.
        let mut poll = Message::new("m3", "c@s.whatsapp.net", 1);
        poll.kind = MessageKind::Poll;
        assert_eq!(body_text(&poll), "[poll]");
    }

    #[test]
    fn a_call_is_drawn_above_the_panes() {
        let mut app = App::default();
        app.call = Some(crate::app::IncomingCall {
            call_id: String::from("c1"),
            who: String::from("Meera"),
            at: std::time::Instant::now(),
        });
        let frame = rows(&app, 90, 30).join("\n");
        assert!(frame.contains("Meera is calling"), "{frame}");
        assert!(frame.contains("cannot answer"), "{frame}");
        assert!(
            frame.contains("pick a chat"),
            "the panes are still drawn under it: {frame}"
        );
    }

    #[test]
    fn a_row_with_no_preview_yet_says_so_instead_of_a_blank_line() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: String::from("a@s.whatsapp.net"),
            name: String::from("Meera"),
            last_message_at: 1_700_000_000_000,
            ..Default::default()
        }];
        let frame = rows(&app, 90, 30).join("\n");
        assert!(frame.contains("Meera"), "{frame}");
        assert!(
            frame.contains("no preview yet"),
            "a line nobody sent is not an empty chat: {frame}"
        );

        // A row that does have a line shows it, and not the words for a missing
        // one.
        app.chats[0].preview = Some(String::from("see you at seven"));
        let frame = rows(&app, 90, 30).join("\n");
        assert!(frame.contains("see you at seven"), "{frame}");
        assert!(!frame.contains("no preview yet"), "{frame}");
    }

    #[test]
    fn the_header_says_when_this_chats_messages_disappear() {
        let mut app = App::default();
        let mut first = Message::new("m1", "c@s.whatsapp.net", 1_700_000_000_000);
        first.text = Some("hello".into());
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![first],
            ephemeral_secs: 86_400,
            ..Default::default()
        });
        app.focus = Focus::Thread;
        let frame = rows(&app, 90, 30).join("\n");
        assert!(
            frame.contains("disappearing 24h"),
            "a message that will vanish says so before it does: {frame}"
        );

        // No timer, no words about one.
        if let Some(open) = app.open.as_mut() {
            open.ephemeral_secs = 0;
        }
        let frame = rows(&app, 90, 30).join("\n");
        assert!(!frame.contains("disappearing"), "{frame}");
    }

    #[test]
    fn the_header_says_whether_the_person_is_online() {
        let mut app = App::default();
        let mut first = Message::new("m1", "c@s.whatsapp.net", 1_700_000_000_000);
        first.text = Some("hello".into());
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![first],
            presence: crate::app::Presence {
                online: true,
                last_seen: None,
            },
            ..Default::default()
        });
        app.focus = Focus::Thread;

        let frame = rows(&app, 90, 30).join("\n");
        assert!(frame.contains("online"), "the header says so: {frame}");
        assert!(frame.contains("Meera"), "beside the name: {frame}");

        // Nothing known says nothing, rather than leaving a made-up line.
        if let Some(open) = app.open.as_mut() {
            open.presence = crate::app::Presence::default();
        }
        let frame = rows(&app, 90, 30).join("\n");
        assert!(!frame.contains("online"), "{frame}");
    }

    #[test]
    fn the_header_says_how_many_messages_are_below_the_fold() {
        let mut app = App::default();
        let mut first = Message::new("m1", "c@s.whatsapp.net", 1_700_000_000_000);
        first.text = Some("already read".into());
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![first],
            below_fold: 2,
            ..Default::default()
        });
        app.focus = Focus::Thread;

        let frame = rows(&app, 90, 30).join("\n");
        assert!(
            frame.contains("2 new below"),
            "the header counts them: {frame}"
        );
        assert!(
            frame.contains("new below · G"),
            "and names the key that brings them into view: {frame}"
        );
        assert!(
            frame.contains("Meera"),
            "the name is still there beside it: {frame}"
        );

        // With nothing below the fold the header says nothing about it.
        if let Some(open) = app.open.as_mut() {
            open.below_fold = 0;
        }
        let frame = rows(&app, 90, 30).join("\n");
        assert!(!frame.contains("new below"), "{frame}");
        assert!(frame.contains("Meera"), "{frame}");
    }

    #[test]
    fn the_thread_draws_the_line_where_the_unread_messages_start() {
        let mut app = App::default();
        let mut first = Message::new("m1", "c@s.whatsapp.net", 1_700_000_000_000);
        first.sender_name = "Meera".into();
        first.text = Some("already read".into());
        let mut second = Message::new("m2", "c@s.whatsapp.net", 1_700_000_001_000);
        second.sender_name = "Meera".into();
        second.text = Some("the new one".into());
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![first, second],
            unread_from: Some("m2".into()),
            ..Default::default()
        });
        app.focus = Focus::Thread;

        let frame = rows(&app, 90, 30);
        let divider = frame
            .iter()
            .position(|row| row.contains("unread messages"))
            .expect("the line is drawn");
        let read_row = frame
            .iter()
            .position(|row| row.contains("already read"))
            .expect("the read message is drawn");
        let new_row = frame
            .iter()
            .position(|row| row.contains("the new one"))
            .expect("the unread message is drawn");
        assert!(
            read_row < divider && divider < new_row,
            "the line sits between the two: {frame:?}"
        );

        // Without it nothing moves: the same messages draw one line higher.
        let mut without = App::default();
        let mut plain_first = Message::new("m1", "c@s.whatsapp.net", 1_700_000_000_000);
        plain_first.sender_name = "Meera".into();
        plain_first.text = Some("already read".into());
        let mut plain_second = Message::new("m2", "c@s.whatsapp.net", 1_700_000_001_000);
        plain_second.sender_name = "Meera".into();
        plain_second.text = Some("the new one".into());
        without.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![plain_first, plain_second],
            ..Default::default()
        });
        without.focus = Focus::Thread;
        let plain = rows(&without, 90, 30);
        assert!(
            !plain.iter().any(|row| row.contains("unread messages")),
            "and it is not drawn when there is nothing unread"
        );
        let new_row_plain = plain
            .iter()
            .position(|row| row.contains("the new one"))
            .expect("drawn either way");
        assert_eq!(
            new_row_plain + 1,
            new_row,
            "the divider takes one line of its own, and the index knows it"
        );
    }

    #[test]
    fn an_empty_box_says_which_chat_it_would_send_to() {
        let mut app = app_with(2);
        app.focus = Focus::Composer;
        let frame = rows(&app, 90, 30).join("\n");
        assert!(
            frame.contains("message Aarav"),
            "the empty box names the chat: {frame}"
        );

        // Once there are words, the box shows them and not the hint.
        app.composer = "hello".into();
        let frame = rows(&app, 90, 30).join("\n");
        assert!(frame.contains("hello"), "{frame}");
        assert!(!frame.contains("message Aarav"), "the hint is gone: {frame}");
    }

    #[test]
    fn the_box_draws_a_cursor_where_the_next_letter_goes() {
        fn cursor_of(app: &App, width: u16, height: u16) -> (u16, u16) {
            let mut terminal =
                Terminal::new(TestBackend::new(width, height)).expect("terminal");
            terminal.draw(|frame| draw(frame, app)).expect("draw");
            let at = terminal.backend().cursor_position();
            (at.x, at.y)
        }

        let mut app = app_with(2);
        app.composer = "hello".into();
        app.focus = Focus::Composer;
        app.composer_caret = 5;

        let at_end = cursor_of(&app, 90, 30);
        app.composer_caret = 0;
        let at_start = cursor_of(&app, 90, 30);
        assert_eq!(at_start.1, at_end.1, "both are on the box's line");
        assert_eq!(
            at_end.0,
            at_start.0 + 5,
            "the cursor is five letters to the right at the end"
        );

        // A box that does not have the keys draws no cursor of its own.
        app.focus = Focus::Thread;
        let elsewhere = cursor_of(&app, 90, 30);
        assert_ne!(elsewhere, at_start, "no cursor in the box while it is not typing");
    }

    #[test]
    fn a_chat_row_fits_a_narrow_panel_and_uses_a_wide_one() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: "919999999999@s.whatsapp.net".into(),
            name: "Meera with a rather long name".into(),
            preview: Some("and a preview that is also quite long".into()),
            // Now, so the row shows a clock time rather than a date.
            last_message_at: chrono::Local::now().timestamp_millis(),
            unread: true,
            unread_count: Some(3),
            ..Default::default()
        }];
        app.focus = Focus::List;

        // Narrow: nothing may spill past the panel's width.
        let narrow = rows(&app, 64, 24);
        let list_row = narrow
            .iter()
            .find(|row| row.contains("Meera"))
            .expect("the chat is listed")
            .clone();
        assert!(
            list_row.contains('…'),
            "a narrow panel cuts the name rather than pushing the time off: {list_row:?}"
        );
        assert!(
            list_row.contains(':'),
            "and the time is still on it: {list_row:?}"
        );

        // A name that fits is shown whole: the row cuts by the room it has, not
        // by a fixed count.
        app.chats[0].name = String::from("Meera");
        let short = rows(&app, 64, 24);
        let short_row = short
            .iter()
            .find(|row| row.contains("Meera"))
            .expect("the chat is listed")
            .clone();
        assert!(
            !short_row.contains('…'),
            "a short name is not cut: {short_row:?}"
        );
    }

    #[test]
    fn the_box_shows_the_end_of_a_long_message_being_typed() {
        let mut app = app_with(1);
        app.focus = Focus::Composer;
        app.composer = String::from(
            "the start of a very long message that keeps going and going until it is much longer than the box",
        );
        let frame = rows(&app, 90, 24).join("\n");
        assert!(
            frame.contains("longer than the box"),
            "the end of the text is on screen: {frame}"
        );
        assert!(
            !frame.contains("the start of a very long message"),
            "and the beginning has scrolled off: {frame}"
        );
    }

    #[test]
    fn scrolling_by_hand_is_not_dragged_back_to_the_cursor() {
        let mut app = app_with(40);
        app.after_draw();
        let bottom = rows(&app, 90, 24);
        assert!(
            bottom.iter().any(|row| row.contains("message 39")),
            "the newest message is on screen to begin with: {bottom:?}"
        );

        // Up in the thread scrolls towards the past without moving the cursor.
        app.focus = Focus::Thread;
        for _ in 0..8 {
            app.on_up();
        }
        app.after_draw();
        let scrolled = rows(&app, 90, 24);
        assert!(
            !scrolled.iter().any(|row| row.contains("message 39")),
            "the window stayed where it was put: {scrolled:?}"
        );

    }

    #[test]
    fn the_cursor_is_marked_on_screen() {
        let mut app = app_with(3);
        app.after_draw();
        app.cursor_older();
        let frame = rows(&app, 90, 30);
        assert!(
            frame.iter().any(|row| row.contains('▸')),
            "the cursor is drawn: {frame:?}"
        );
    }

    #[test]
    fn the_key_list_draws_over_a_whole_frame_and_the_thread_stays_behind_it() {
        let mut app = app_with(4);
        app.open_overlay(crate::overlay::Overlay::help());
        let frame = rows(&app, 90, 30);
        assert!(frame.iter().any(|row| row.contains("keys")), "{frame:?}");
        // The first page of the list; the rest is a pgdn away.
        assert!(frame.iter().any(|row| row.contains("ctrl-f")));
        assert!(frame.iter().any(|row| row.contains("page 1 of 2")));
        // The box covers the body of the thread, so the row that proves the thread
        // is still drawn behind it is the head of the message at the top of the
        // pane, above the box: in a one-to-one chat that head is the time.
        assert!(
            frame.iter().any(|row| row.contains("3:43")),
            "the thread is still there behind the box: {frame:?}"
        );
    }

    #[test]
    fn a_picture_is_asked_for_at_the_width_of_the_pane_in_steps_of_eight() {
        use crate::app::tile_cols;
        assert_eq!(tile_cols(90), 64, "a wide pane is capped, not unbounded");
        assert_eq!(tile_cols(34), 32, "two cells of padding come off first");
        assert_eq!(tile_cols(20), 16, "bucketed down to eight");
        assert_eq!(tile_cols(4), 8, "a narrow pane still asks for something");
        assert_eq!(tile_cols(0), 8, "and an unmeasured frame asks for the minimum");
    }

    #[test]
    fn a_redraw_does_not_ask_again_but_a_resize_does() {
        let mut app = with_a_photo(2);
        app.thread_width.set(34);
        app.after_draw();
        let first = app.drain_pending();
        assert_eq!(first.len(), 1, "one picture, one ask");
        match &first[0] {
            Command::MediaTile { cols, rows, path } => {
                assert_eq!(*cols, 32);
                assert_eq!(*rows, crate::app::TILE_ROWS);
                assert_eq!(path, "a.png");
            }
            other => panic!("{other:?}"),
        }
        app.after_draw();
        assert!(app.drain_pending().is_empty(), "the same width asks once");
        app.thread_width.set(90);
        app.after_draw();
        let again = app.drain_pending();
        assert_eq!(again.len(), 1, "a wider pane asks for a bigger decode");
    }

    #[test]
    fn a_message_arriving_while_scrolled_up_does_not_move_the_view() {
        let mut app = app_with(40);
        for _ in 0..6 {
            app.on_up();
        }
        let before = rows(&app, 90, 24);
        app.open.as_mut().expect("open").messages.push(message(99));
        let after = rows(&app, 90, 24);
        for row in 2..10 {
            assert_eq!(before[row], after[row], "row {row} moved");
        }
    }

    #[test]
    fn at_the_bottom_a_new_message_is_what_you_see() {
        let mut app = app_with(40);
        let before = rows(&app, 90, 24);
        app.open.as_mut().expect("open").messages.push(message(99));
        let after = rows(&app, 90, 24);
        assert_ne!(before, after, "the newest message is on screen at the bottom");
        assert!(
            after.iter().any(|row| row.contains("message 99")),
            "and it is the one that arrived"
        );
    }
}

/// The lines one message takes. `pub(crate)` because the line index measures
/// with this exact function, and a measurement that used a different wrapper
/// would disagree with the frame it is measured for.
/// The line that separates one day's messages from the next, the way WhatsApp Web
/// does it: "Today" and "Yesterday" for the two days a person is most likely to
/// mean, the weekday inside the last week, and the date before that.
///
/// The thread drew a bare run of messages with only a clock on each, so a person
/// scrolling a long conversation could not tell where one day ended and the next
/// began.
pub(crate) fn day_line(ts: i64, now: i64) -> String {
    use chrono::{Local, TimeZone};
    let Some(at) = Local.timestamp_millis_opt(ts).single() else {
        return String::from("  ");
    };
    let today = Local
        .timestamp_millis_opt(now)
        .single()
        .map(|t| t.date_naive());
    let day = at.date_naive();
    let days = today.map(|today| (today - day).num_days());
    let words = match days {
        Some(0) => String::from("Today"),
        Some(1) => String::from("Yesterday"),
        Some(n) if n > 1 && n < 7 => at.format("%A").to_string(),
        _ => at.format("%d/%m/%Y").to_string(),
    };
    format!("  {words}")
}

pub(crate) fn message_lines(message: &Message, width: u16, name: bool) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let body_style = if message.from_me {
        Style::default().fg(palette::TEXT).bg(palette::BUBBLE_SELF)
    } else {
        Style::default().fg(palette::TEXT)
    };
    let name_style = if message.from_me {
        Style::default().fg(palette::ACCENT)
    } else {
        Style::default().fg(palette::TEXT).add_modifier(Modifier::BOLD)
    };

    // The name and the time share one line, and a line that wrapped would take
    // more room than the index measured for this message: a long name is cut so
    // the time stays on it.
    let when = message_time(message.ts);
    // An own message says how far it got, the way WhatsApp does: the tick is
    // the last thing on the line, so the name is cut to leave room for it.
    let tick = if message.from_me {
        ack_glyph(message.ack)
    } else {
        ""
    };
    let tick_room = if tick.is_empty() {
        0
    } else {
        tick.chars().count() + 1
    };
    let name_room = (width as usize)
        .saturating_sub(2 + when.chars().count() + 2 + tick_room)
        .max(6);
    // The name is drawn where it says who is speaking: never in a one-to-one
    // chat, where the header above the thread already carries it, and once per run
    // in a group. The index decides which rows those are, so the two agree.
    let mut head = Vec::new();
    if name {
        head.push(Span::styled(
            format!(" {}", truncate(&message.sender_name, name_room)),
            name_style,
        ));
        head.push(Span::raw("  "));
    } else {
        head.push(Span::raw(" "));
    }
    head.push(Span::styled(when, Style::default().fg(palette::DIM)));
    if !tick.is_empty() {
        head.push(Span::raw(" "));
        head.push(Span::styled(
            tick,
            match message.ack {
                Ack::Read | Ack::Played => Style::default().fg(palette::ACCENT),
                Ack::Failed => Style::default().fg(palette::WARN),
                _ => Style::default().fg(palette::DIM),
            },
        ));
    }
    out.push(Line::from(head));

    if let Some(reply) = &message.reply_preview {
        out.push(Line::from(vec![
            Span::styled(" │ ", Style::default().fg(palette::ACCENT_DIM)),
            Span::styled(truncate(reply, width.saturating_sub(6) as usize), Style::default().fg(palette::DIM)),
        ]));
    }

    // A poll is drawn as itself rather than as one line of text: the question,
    // then every option with how many people picked it and a mark on the ones
    // this account chose. A poll whose options have not arrived says so instead
    // of showing a question with nothing under it.
    if message.kind == MessageKind::Poll
        && let Some(poll) = message.poll.as_ref()
    {
        out.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                poll.question.clone(),
                Style::default()
                    .fg(palette::TEXT)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        if poll.options.is_empty() {
            out.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    "the options have not arrived",
                    Style::default().fg(palette::FAINT),
                ),
            ]));
            return out;
        }
        let total: u32 = poll.options.iter().map(|option| option.votes).sum();
        // This account's own answer is known even when no tally is: a linked
        // device is never told the counts. A card that printed "no votes yet"
        // under an option this account had picked would contradict its own
        // mark, so when the answer is the only thing known it says that once.
        let mine = !poll.my_votes.is_empty();
        for option in &poll.options {
            let chosen = poll.my_votes.iter().any(|vote| vote == &option.name);
            let share = if total == 0 {
                0
            } else {
                (option.votes as u64 * 100 / total as u64) as u32
            };
            out.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    if chosen { "● " } else { "○ " },
                    Style::default().fg(if chosen {
                        palette::ACCENT
                    } else {
                        palette::DIM
                    }),
                ),
                Span::styled(
                    option.name.clone(),
                    if chosen {
                        body_style.add_modifier(Modifier::BOLD)
                    } else {
                        body_style
                    },
                ),
                Span::styled(
                    if total > 0 {
                        format!("  {} ({share}%)", option.votes)
                    } else if mine {
                        // Nothing to say on the line: this account's own answer
                        // is the only thing known, and it is already marked.
                        String::new()
                    } else {
                        "  no votes yet".to_string()
                    },
                    Style::default().fg(palette::DIM),
                ),
            ]));
        }
        if total == 0 && mine {
            out.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    "your answer, not the counts: a linked device is not told them",
                    Style::default().fg(palette::FAINT),
                ),
            ]));
        }
        if poll.max_answers > 1 {
            out.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    format!("pick up to {}", poll.max_answers),
                    Style::default().fg(palette::FAINT),
                ),
            ]));
        }
        return out;
    }

    // An image whose bytes are on disk reserves a fixed block of rows whether or
    // not its pixels have arrived: the line index measures with this exact
    // function, so a tile that lands late must not shift the lines under it.
    if message.kind == MessageKind::Image
        && message
            .media
            .as_ref()
            .map(|m| m.state == MediaState::Ready && m.local_path.is_some())
            .unwrap_or(false)
    {
        out.push(Line::from(vec![
            Span::raw(" "),
            Span::styled("[photo]", Style::default().fg(palette::DIM)),
        ]));
        for _ in 0..crate::app::TILE_ROWS {
            out.push(Line::from(""));
        }
        if let Some(caption) = message.text.as_deref().filter(|text| !text.is_empty()) {
            for line in caption.lines() {
                out.push(Line::from(vec![
                    Span::raw(" "),
                    Span::styled(line.to_string(), body_style),
                ]));
            }
        }
        return out;
    }

    let text = body_text(message);

    for line in text.lines() {
        out.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(line.to_string(), body_style),
        ]));
    }

    if !message.reactions.is_empty() {
        let summary = message
            .reactions
            .iter()
            .map(|r| r.emoji.clone())
            .collect::<Vec<_>>()
            .join(" ");
        out.push(Line::from(Span::styled(
            format!("  {summary}"),
            Style::default().fg(palette::DIM),
        )));
    }

    // A channel post carries two numbers the chat endpoint does not: how far it
    // went. Views are reported only to a channel's admins, so a zero is left out
    // rather than claimed, and a post with neither number gets no line at all.
    let views = message.views.unwrap_or(0);
    let forwards = message.forwards.unwrap_or(0);
    if views > 0 || forwards > 0 {
        let mut parts: Vec<String> = Vec::new();
        if views > 0 {
            parts.push(format!("{views} view{}", if views == 1 { "" } else { "s" }));
        }
        if forwards > 0 {
            parts.push(format!(
                "{forwards} forward{}",
                if forwards == 1 { "" } else { "s" }
            ));
        }
        out.push(Line::from(Span::styled(
            format!("  {}", parts.join(" · ")),
            Style::default().fg(palette::DIM),
        )));
    }

    // The tick is not drawn again here. It sits at the end of the head row, and
    // this block drew it a second time on a row of its own: an own message showed
    // its tick twice, and the index counted a row the reader did not need.
    out.push(Line::from(""));
    out
}

/// Draw every inline photo that has arrived over the rows its message reserved.
fn draw_tiles(
    buf: &mut ratatui::buffer::Buffer,
    body: Rect,
    open: &crate::app::OpenChat,
    app: &App,
    top_line: usize,
) {
    let tiles = app.tiles.borrow();
    let index = app.index.borrow();
    for message in &open.messages {
        let Some(path) = message.media.as_ref().and_then(|m| m.local_path.as_deref()) else {
            continue;
        };
        let Some(first) = index.first_line_of(&message.id) else {
            continue;
        };
        // The name line and the [photo] line sit above the picture, and a day
        // separator may sit above those: the tile starts from the line the index
        // says this message's own content begins on.
        let row = index.body_top_of(&message.id).unwrap_or(first) + 2;
        let top = body.y as i32 + row as i32 - top_line as i32;
        // A picture taller than the pane is drawn from wherever the pane starts,
        // rather than dropped whole. Reserved rows left blank with a caption
        // under them read as a photo that failed to load, which is a worse lie
        // than showing the part of it that fits.
        let skip = (body.y as i32 - top).max(0) as u16;
        let visible_top = top.max(body.y as i32) as u16;
        let room = (body.y + body.height).saturating_sub(visible_top);
        if room == 0 {
            continue;
        }
        let Some(tile) = tiles.peek(path) else {
            // The bytes have not arrived. The rows are reserved and blank, and on
            // a short pane the [photo] line above them is scrolled away, so the
            // first row that is visible says what is coming instead of leaving a
            // gap with no reason for it.
            if skip > 0 {
                let mut x = body.x + 1;
                for ch in "[photo]".chars() {
                    if let Some(cell) = buf.cell_mut((x, visible_top)) {
                        let mut glyph = [0u8; 4];
                        cell.set_symbol(ch.encode_utf8(&mut glyph));
                        cell.set_fg(palette::DIM);
                    }
                    x = x.saturating_add(1);
                    if x >= body.x + body.width {
                        break;
                    }
                }
            }
            continue;
        };
        let wanted = tile.height().min(crate::app::TILE_ROWS);
        let height = wanted.saturating_sub(skip).min(room);
        if height == 0 || wanted == 0 {
            continue;
        }
        let area = Rect {
            x: body.x + 1,
            y: visible_top,
            width: body.width.saturating_sub(2),
            height,
        };
        crate::tile::draw_from(buf, area, tile, skip);
    }
}

/// The notes that only need a moment: newest at the bottom, right-aligned so
/// they do not sit on top of the status line's own words, and cut to the frame
/// where one is longer than the screen.
fn draw_toasts(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let room = area.width.saturating_sub(3) as usize;
    let lines: Vec<Line> = app
        .toasts
        .iter()
        .take(crate::app::TOAST_LIMIT)
        .map(|toast| {
            Line::from(vec![
                Span::styled(
                    truncate(&toast.text, room),
                    Style::default().fg(palette::TEXT),
                ),
                Span::raw(" "),
            ])
        })
        .collect();
    frame.render_widget(
        Paragraph::new(lines)
            .alignment(ratatui::layout::Alignment::Right)
            .style(Style::default().bg(palette::GROUND)),
        area,
    );
}

fn draw_status(frame: &mut Frame<'_>, app: &App, area: Rect) {
    use unicode_width::UnicodeWidthStr;
    let (connection, colour) = match app.bridge {
        joney_protocol::BridgeConnState::Ok => ("● connected", palette::OK),
        joney_protocol::BridgeConnState::Offline => ("○ offline", palette::DANGER),
        joney_protocol::BridgeConnState::Reconnecting => ("◐ reconnecting", palette::WARN),
        joney_protocol::BridgeConnState::LoggedOut => ("○ logged out", palette::DANGER),
    };
    let clock = chrono::Local::now().format("%-I:%M %p").to_string().to_lowercase();
    // The row holds the connection state, the sentence and the clock, and it is
    // one row. A sentence longer than the room it had ran past the right edge and
    // took the clock with it, so it is cut to what is left and the ellipsis says
    // it was cut. A refusal's reason is often at the end of it.
    let fixed = 1 + connection.width() + 2 + 1 + clock.width();
    let room = (area.width as usize).saturating_sub(fixed);
    let line = Line::from(vec![
        Span::raw(" "),
        Span::styled(connection, Style::default().fg(colour)),
        Span::raw("  "),
        Span::styled(truncate(&app.status, room), Style::default().fg(palette::DIM)),
        Span::raw(" "),
        Span::styled(clock, Style::default().fg(palette::DIM)),
    ]);
    frame.render_widget(
        Paragraph::new(line).style(Style::default().bg(palette::GROUND)),
        area,
    );
}

/// Pad a line so it sits in the middle of `width` columns.
fn centre(text: &str, width: u16) -> String {
    use unicode_width::UnicodeWidthChar;
    // A sentence wider than the panel is cut to it first: a long label name
    // used to run past the edge and be clipped there, which loses both the end
    // of the sentence and the centring.
    let text = truncate(text, width as usize);
    let used: usize = text.chars().map(|c| c.width().unwrap_or(1)).sum();
    let pad = (width as usize).saturating_sub(used) / 2;
    format!("{}{}", " ".repeat(pad), text)
}

/// Break text into lines no wider than `width` display columns, at spaces
/// where it can and mid-word where it cannot, keeping every character.
fn wrap_text(text: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthChar;
    let width = width.max(1);
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut line: Vec<char> = Vec::new();
        let mut used = 0usize;
        // Where the last space on this line is, so a break can go back there
        // when the next word does not fit.
        let mut last_space: Option<usize> = None;
        for ch in paragraph.chars() {
            let w = ch.width().unwrap_or(1);
            // A full line breaks at its last space when it has one, and where
            // it is when it has not: a word wider than the box (a pasted link
            // is one word) is broken rather than run past the edge.
            while used + w > width && !line.is_empty() {
                match last_space.take() {
                    Some(at) if at > 0 => {
                        out.push(line[..at].iter().collect());
                        line.drain(..=at);
                        used = line.iter().map(|c| c.width().unwrap_or(1)).sum();
                    }
                    _ => {
                        out.push(line.iter().collect());
                        line.clear();
                        used = 0;
                    }
                }
            }
            if ch == ' ' {
                last_space = Some(line.len());
            }
            line.push(ch);
            used += w;
        }
        out.push(line.into_iter().collect());
    }
    out
}

/// Truncate to `max` display columns, with an ellipsis.
pub(crate) fn truncate(text: &str, max: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    // A budget of nothing leaves nothing: the ellipsis is a column of its own
    // and would overflow the room it was given.
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(1);
        if used + w > max.saturating_sub(1) {
            out.push('…');
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

/// The border style overlays will use, kept here so there is one answer.
pub fn overlay_block<'a>(title: &'a str) -> Block<'a> {
    Block::default()
        .title(title)
        .borders(ratatui::widgets::Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(palette::LINE))
        .style(Style::default().bg(palette::RAISED))
}

/// Unused today, kept so the rail's chat kinds have one mapping.
pub fn kind_glyph(kind: ChatKind) -> &'static str {
    chat_glyph(kind)
}

/// A colour for tests and for the keyboard help overlay later.
pub const ACCENT: Color = palette::ACCENT;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_reads_the_way_a_person_says_it() {
        assert_eq!(crate::ui::counted(1, "answer", "answers"), "1 answer");
        assert_eq!(crate::ui::counted(3, "answer", "answers"), "3 answers");
        assert_eq!(crate::ui::counted(0, "answer", "answers"), "0 answers");
        assert_eq!(
            crate::ui::counted(1, "earlier version", "earlier versions"),
            "1 earlier version"
        );
    }

    #[test]
    fn truncation_counts_display_columns() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 6), "hello…");
    }
}
