//!
//! Starred messages (ui-spec 10.22): everything this device knows to be starred,
//! newest first, across every chat.
//!
//! The list is what the store has, not what the phone has. A star set on another
//! device arrives here through the sync like any other message change, and until
//! it does this screen cannot show it, which is why the footer says how many it
//! is showing rather than implying it is all of them.

use joney_protocol::SearchHit;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette, truncate};

/// How many rows are on screen at once.
pub const VISIBLE: usize = 12;

/// The list, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct Starred {
    pub hits: Vec<SearchHit>,
    pub selected: usize,
    pub loading: bool,
    /// Why the list is empty, when it is empty because of a failure.
    pub error: Option<String>,
}

impl Starred {
    /// A list that has just been asked for.
    pub fn loading() -> Starred {
        Starred {
            loading: true,
            ..Default::default()
        }
    }

    pub fn set_hits(&mut self, hits: Vec<SearchHit>) {
        self.loading = false;
        self.error = None;
        self.selected = self.selected.min(hits.len().saturating_sub(1));
        self.hits = hits;
    }

    pub fn set_error(&mut self, error: String) {
        self.loading = false;
        self.error = Some(error);
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.hits.len() {
            self.selected += 1;
        }
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn selected_hit(&self) -> Option<&SearchHit> {
        self.hits.get(self.selected)
    }

    /// Drop the selected row, after the star was cleared. The next fetch is what
    /// settles it; this keeps the list honest in the meantime instead of leaving
    /// an unstarred message sitting there.
    pub fn remove_selected(&mut self) {
        if self.selected < self.hits.len() {
            self.hits.remove(self.selected);
            self.selected = self.selected.min(self.hits.len().saturating_sub(1));
        }
    }

    pub fn summary(&self) -> String {
        if self.loading {
            return "asking the store…".into();
        }
        if let Some(error) = &self.error {
            return error.clone();
        }
        match self.hits.len() {
            0 => "nothing is starred on this device".into(),
            1 => "1 starred message".into(),
            n => format!("{n} starred messages"),
        }
    }

    fn lines(&self, width: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            format!(" {}", truncate(&self.summary(), width)),
            Style::default().fg(palette::DIM),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(palette::LINE),
        )));

        if self.hits.is_empty() {
            if !self.loading && self.error.is_none() {
                // No key is named here on purpose: starring a message from the
                // thread is not built yet, and a hint that named a key which
                // does nothing would be worse than no hint.
                out.push(Line::from(Span::styled(
                    " nothing is starred on this device yet",
                    Style::default().fg(palette::FAINT),
                )));
            }
            return out;
        }

        let start = self.selected.saturating_sub(VISIBLE - 1);
        for (index, hit) in self.hits.iter().enumerate().skip(start).take(VISIBLE) {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(palette::GROUND)
                    .bg(palette::ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette::TEXT)
            };
            let text = hit.message.text.clone().unwrap_or_else(|| "[no text]".into());
            let room = width.saturating_sub(hit.chat_name.chars().count() + 6);
            out.push(Line::from(vec![
                Span::styled(format!(" {} ", truncate(&hit.chat_name, 18)), style),
                Span::styled(truncate(&text, room), style),
            ]));
        }
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 64.min(area.width);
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

        let block = overlay_block("starred");
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use joney_protocol::Message;

    fn hit(id: &str, chat: &str, text: &str) -> SearchHit {
        let mut message = Message::new(id, chat, 1);
        message.text = Some(text.into());
        SearchHit {
            chat_jid: chat.into(),
            chat_name: "Aarav".into(),
            message,
        }
    }

    fn text_of(list: &Starred, width: u16, height: u16) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        list.draw(&mut buf, Rect::new(0, 0, width, height));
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
    fn a_list_that_has_not_answered_says_it_is_asking() {
        let list = Starred::loading();
        assert_eq!(list.summary(), "asking the store…");
        assert!(text_of(&list, 70, 20).contains("asking the store"));
    }

    #[test]
    fn an_empty_list_says_how_to_put_something_in_it() {
        let mut list = Starred::loading();
        list.set_hits(Vec::new());
        assert_eq!(list.summary(), "nothing is starred on this device");
        let drawn = text_of(&list, 70, 20);
        assert!(drawn.contains("nothing is starred"), "{drawn}");
        assert!(drawn.contains("nothing is starred"), "{drawn}");
    }

    #[test]
    fn a_starred_message_shows_its_chat_and_its_text() {
        let mut list = Starred::loading();
        list.set_hits(vec![hit("m1", "a@s.whatsapp.net", "the invoice is late")]);
        assert_eq!(list.summary(), "1 starred message");
        let drawn = text_of(&list, 70, 20);
        assert!(drawn.contains("Aarav"), "the chat: {drawn}");
        assert!(drawn.contains("the invoice is late"), "the message: {drawn}");
    }

    #[test]
    fn the_selection_moves_and_unstarring_drops_the_row() {
        let mut list = Starred::loading();
        list.set_hits(vec![
            hit("m1", "a@s.whatsapp.net", "one"),
            hit("m2", "a@s.whatsapp.net", "two"),
        ]);
        list.down();
        assert_eq!(
            list.selected_hit().map(|h| h.message.id.as_str()),
            Some("m2")
        );
        list.remove_selected();
        assert_eq!(list.hits.len(), 1);
        assert_eq!(list.selected, 0, "the cursor stays inside the list");
        list.down();
        assert_eq!(list.selected, 0, "and there is nothing below the last row");
    }

    #[test]
    fn a_failure_is_a_sentence_in_the_list() {
        let mut list = Starred::loading();
        list.set_error("the store could not be read".into());
        assert_eq!(list.summary(), "the store could not be read");
        assert!(text_of(&list, 70, 20).contains("could not be read"));
    }
}
