//! The blocklist (ctrl-x): the numbers this account has blocked, and unblocking
//! one.
//!
//! The list always comes from the server's answer, never from what a key did: a
//! block that the server refused would otherwise look like a block on screen.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::themes::Skin;
use crate::ui::{card, truncate};

/// How many numbers are on screen at once.
pub const VISIBLE: usize = 12;

/// The card, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct Blocked {
    pub ids: Vec<String>,
    pub selected: usize,
    /// Whether the server has answered. An empty list before then is "asking",
    /// not "nobody is blocked".
    pub answered: bool,
    pub error: Option<String>,
    /// The number an unblock was asked for, waiting for a second press.
    pub asking: Option<String>,
}

impl Blocked {
    pub fn loading() -> Blocked {
        Blocked::default()
    }

    pub fn set_ids(&mut self, ids: Vec<String>) {
        self.selected = self.selected.min(ids.len().saturating_sub(1));
        self.ids = ids;
        self.answered = true;
        self.error = None;
        self.asking = None;
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
        self.answered = true;
        self.asking = None;
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.ids.len() {
            self.selected += 1;
        }
        self.asking = None;
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
        self.asking = None;
    }

    pub fn chosen(&self) -> Option<&String> {
        self.ids.get(self.selected)
    }

    /// Ask to unblock the number under the cursor. The first press only asks.
    pub fn ask_unblock(&mut self) -> Option<String> {
        let Some(jid) = self.chosen().cloned() else {
            return None;
        };
        if self.asking.as_deref() == Some(jid.as_str()) {
            self.asking = None;
            return Some(jid);
        }
        self.asking = Some(jid);
        None
    }

    fn lines(&self, width: usize, s: &Skin) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {}", truncate(error, width)),
                Style::default().fg(s.bad.into()),
            )));
            return out;
        }
        if !self.answered {
            out.push(Line::from(Span::styled(
                " asking the server…",
                Style::default().fg(s.faint.into()),
            )));
            return out;
        }
        if self.ids.is_empty() {
            out.push(Line::from(Span::styled(
                " nobody is blocked",
                Style::default().fg(s.faint.into()),
            )));
            return out;
        }

        if let Some(asking) = &self.asking {
            out.push(Line::from(Span::styled(
                format!(" press u again to unblock {}", crate::ui::phone(asking)),
                Style::default().fg(s.bad.into()),
            )));
        }

        let start = self.selected.saturating_sub(VISIBLE - 1);
        for (index, jid) in self.ids.iter().enumerate().skip(start).take(VISIBLE) {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(s.paper.into())
                    .bg(s.accent.into())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(s.text.into())
            };
            // A blocked number is somebody's number, not the server it lives
            // on: "9199...@s.whatsapp.net" is a wire address, and the same rule
            // the group card's member list follows applies to a list of people.
            out.push(Line::from(Span::styled(
                format!(" {}", truncate(&crate::ui::phone(jid), width)),
                style,
            )));
        }
        out.push(Line::from(Span::styled(
            " u unblock · esc close",
            Style::default().fg(s.dim.into()),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin) {
        let width = 46.min(area.width);
        let lines = self.lines(width.saturating_sub(2) as usize, s);
        let height = (lines.len() as u16 + 2).min(area.height);
        let rect = centred(area, width, height);

        for y in rect.y..rect.y.saturating_add(rect.height) {
            for x in rect.x..rect.x.saturating_add(rect.width) {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_symbol(" ");
                    cell.set_fg(s.text.into());
                    cell.set_bg(s.panel.into());
                }
            }
        }

        let inner = card(buf, rect, "blocked numbers", s);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(buf: &Buffer, width: u16, height: u16) -> String {
        let mut out = String::new();
        for y in 0..height {
            for x in 0..width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    /// The list is fixed at twelve rows, and the frame at its smallest is sixteen:
    /// the cursor has to stay on screen and the key line has to stay under it.
    #[test]
    fn a_full_blocked_list_keeps_the_cursor_and_the_keys_at_the_smallest_frame() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Blocked::loading();
        card.set_ids(
            (0..30)
                .map(|n| format!("9190000000{n:02}@s.whatsapp.net"))
                .collect(),
        );
        for _ in 0..29 {
            card.down();
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, 64, 16));
        card.draw(&mut buf, Rect::new(0, 0, 64, 16), s);
        let drawn = text(&buf, 64, 16);
        for row in drawn.lines() {
            println!("|{row}|");
        }
        assert!(
            drawn.contains("+91 90000 00029"),
            "the cursor is on screen: {drawn}"
        );
        assert!(drawn.contains("esc close"), "and the key line: {drawn}");
    }

    fn drawn(card: &Blocked, s: &Skin) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 20));
        card.draw(&mut buf, Rect::new(0, 0, 60, 20), s);
        text(&buf, 60, 20)
    }

    #[test]
    fn a_card_that_has_not_answered_is_asking_not_empty() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let card = Blocked::loading();
        let picture = drawn(&card, s);
        assert!(picture.contains("asking the server"), "{picture}");
        assert!(!picture.contains("nobody is blocked"), "{picture}");
    }

    #[test]
    fn an_account_with_nobody_blocked_is_told_so() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Blocked::loading();
        card.set_ids(Vec::new());
        assert!(drawn(&card, s).contains("nobody is blocked"));    }

    #[test]
    fn the_listed_numbers_can_be_walked_and_the_cursor_stops_at_the_ends() {
        let mut card = Blocked::loading();
        card.set_ids(vec!["9199@s.whatsapp.net".into(), "9188@s.whatsapp.net".into()]);
        assert_eq!(card.chosen().map(String::as_str), Some("9199@s.whatsapp.net"));
        card.down();
        assert_eq!(card.chosen().map(String::as_str), Some("9188@s.whatsapp.net"));
        card.down();
        assert_eq!(card.chosen().map(String::as_str), Some("9188@s.whatsapp.net"));
        card.up();
        card.up();
        assert_eq!(card.chosen().map(String::as_str), Some("9199@s.whatsapp.net"));
    }

    #[test]
    fn unblocking_asks_first_and_the_second_press_names_the_number() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Blocked::loading();
        card.set_ids(vec!["9199@s.whatsapp.net".into()]);
        assert_eq!(card.ask_unblock(), None, "the first press only asks");
        // The number is on the line above; this line only has to ask.
        assert!(drawn(&card, s).contains("press u again to unblock"));        assert_eq!(card.ask_unblock().as_deref(), Some("9199@s.whatsapp.net"));
        assert_eq!(card.asking, None, "the question is answered");
    }

    #[test]
    fn moving_the_cursor_drops_an_unanswered_question() {
        let mut card = Blocked::loading();
        card.set_ids(vec!["9199@s.whatsapp.net".into(), "9188@s.whatsapp.net".into()]);
        assert_eq!(card.ask_unblock(), None);
        card.down();
        assert_eq!(
            card.asking, None,
            "an unblock nobody answered must not fire on the next number"
        );
    }

    #[test]
    fn the_blocked_numbers_are_drawn_as_numbers_not_wire_addresses() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Blocked::loading();
        card.set_ids(vec!["919955550123@s.whatsapp.net".into()]);
        let picture = drawn(&card, s);
        assert!(picture.contains("+91 99555 50123"), "{picture}");
        assert!(
            !picture.contains("@s.whatsapp.net"),
            "a wire address is not something to read in a list of people: {picture}"
        );

        // The question names the same number the row does.
        assert_eq!(card.ask_unblock(), None, "the first press only asks");
        let asking = drawn(&card, s);
        assert!(asking.contains("unblock +91 99555 50123"), "{asking}");
        assert!(!asking.contains("@s.whatsapp.net"), "{asking}");
    }

    #[test]
    fn a_failure_is_a_sentence_not_an_empty_list() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Blocked::loading();
        card.set_error("this store is not paired".into());
        let picture = drawn(&card, s);
        assert!(picture.contains("this store is not paired"), "{picture}");
        assert!(!picture.contains("nobody is blocked"), "{picture}");
    }
}
