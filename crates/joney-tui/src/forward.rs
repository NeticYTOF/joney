//! Where a forwarded message goes.
//!
//! Forwarding sends the message itself, so the only thing to choose is the
//! chat. The list is the chat list as it stands, narrowed to what fits on
//! screen, and one row is chosen.

use joney_protocol::Chat;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette, truncate};

/// How many chats are on screen at once.
pub const VISIBLE: usize = 12;

/// The chooser, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct ForwardPicker {
    /// The chats a message can go to, in the order the list shows them.
    pub chats: Vec<Chat>,
    /// Which row is chosen.
    pub selected: usize,
    /// The message being forwarded, so the question can say which one it is.
    pub message_id: String,
    /// What the message says, one line, so the person knows what they are
    /// sending before they pick a chat.
    pub preview: String,
}

impl ForwardPicker {
    pub fn new(chats: Vec<Chat>, message_id: String, preview: String) -> ForwardPicker {
        ForwardPicker {
            chats,
            selected: 0,
            message_id,
            preview,
        }
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.chats.len() {
            self.selected += 1;
        }
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// The chat this row is, if there is one.
    pub fn chosen(&self) -> Option<&Chat> {
        self.chats.get(self.selected)
    }

    /// Drop a chat that has left the account. A forward to it would go nowhere,
    /// and the row would keep naming a chat that is not there any more.
    pub fn forget_chat(&mut self, jid: &str) {
        if let Some(index) = self.chats.iter().position(|chat| chat.jid == jid) {
            self.chats.remove(index);
            self.selected = self.selected.min(self.chats.len().saturating_sub(1));
        }
    }

    /// Take the account's newest word on a chat, so a row renamed on the phone
    /// is renamed here too instead of offering the name it had when the chooser
    /// opened.
    pub fn refresh_chat(&mut self, chat: &Chat) {
        if let Some(row) = self.chats.iter_mut().find(|row| row.jid == chat.jid) {
            *row = chat.clone();
        }
    }

    fn lines(&self, width: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            format!(
                " forward “{}”",
                truncate(&self.preview.replace('\n', " "), width.saturating_sub(11))
            ),
            Style::default().fg(palette::DIM),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(palette::LINE),
        )));
        if self.chats.is_empty() {
            out.push(Line::from(Span::styled(
                " there are no chats to forward to yet",
                Style::default().fg(palette::FAINT),
            )));
            return out;
        }
        let start = self.selected.saturating_sub(VISIBLE - 1);
        for (index, chat) in self.chats.iter().enumerate().skip(start).take(VISIBLE) {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(palette::GROUND)
                    .bg(palette::ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette::TEXT)
            };
            out.push(Line::from(Span::styled(
                format!(" {}", truncate(&chat.name, width.saturating_sub(2))),
                style,
            )));
        }
        out.push(Line::from(Span::styled(
            " enter forwards · esc cancels",
            Style::default().fg(palette::ACCENT_DIM),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 52.min(area.width);
        let lines = self.lines(width.saturating_sub(2) as usize);
        let height = (lines.len() as u16 + 2).min(area.height);
        let rect = centred(area, width, height);

        for y in rect.y..rect.y.saturating_add(rect.height) {
            for x in rect.x..rect.x.saturating_add(rect.width) {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_symbol(" ");
                    cell.set_fg(palette::TEXT);
                    cell.set_bg(palette::RAISED);
                }
            }
        }

        let block = overlay_block("forward to");
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(jid: &str, name: &str) -> Chat {
        Chat {
            jid: jid.into(),
            name: name.into(),
            ..Default::default()
        }
    }

    fn drawn(picker: &ForwardPicker, width: u16, height: u16) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        picker.draw(&mut buf, Rect::new(0, 0, width, height));
        let mut out = String::new();
        for y in 0..height {
            for x in 0..width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn the_chats_are_listed_and_the_first_one_is_chosen() {
        let picker = ForwardPicker::new(
            vec![chat("a@s.whatsapp.net", "Meera"), chat("b@s.whatsapp.net", "Ravi")],
            "m1".into(),
            "the thing I said".into(),
        );
        assert_eq!(picker.chosen().map(|c| c.name.as_str()), Some("Meera"));
        let drawn = drawn(&picker, 60, 20);
        assert!(drawn.contains("Meera"), "{drawn}");
        assert!(drawn.contains("Ravi"), "{drawn}");
        assert!(
            drawn.contains("the thing I said"),
            "the message being forwarded is named: {drawn}"
        );
        assert!(drawn.contains("enter forwards"), "{drawn}");
    }

    #[test]
    fn the_cursor_moves_and_stops_at_the_ends() {
        let mut picker = ForwardPicker::new(
            vec![chat("a@s.whatsapp.net", "Meera"), chat("b@s.whatsapp.net", "Ravi")],
            "m1".into(),
            "hello".into(),
        );
        picker.down();
        assert_eq!(picker.chosen().map(|c| c.name.as_str()), Some("Ravi"));
        picker.down();
        assert_eq!(
            picker.chosen().map(|c| c.name.as_str()),
            Some("Ravi"),
            "there is nobody below the last chat"
        );
        picker.up();
        assert_eq!(picker.chosen().map(|c| c.name.as_str()), Some("Meera"));
    }

    #[test]
    fn no_chats_says_so_rather_than_drawing_an_empty_box() {
        let picker = ForwardPicker::new(Vec::new(), "m1".into(), "hello".into());
        assert!(picker.chosen().is_none());
        let drawn = drawn(&picker, 60, 20);
        assert!(drawn.contains("no chats to forward to"), "{drawn}");
    }
}
