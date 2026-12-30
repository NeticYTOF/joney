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
use crate::themes::Skin;
use crate::ui::{card, truncate};

/// How many rows are on screen at once.
pub const VISIBLE: usize = 12;

/// How many starred messages are asked for in one page. A full page means the
/// account may hold more than this screen was given, so the summary says so
/// rather than counting a page as the whole account.
pub const LIMIT: u32 = 100;

/// The list, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct Starred {
    pub hits: Vec<SearchHit>,
    pub selected: usize,
    pub loading: bool,
    /// Why the list is empty, when it is empty because of a failure.
    pub error: Option<String>,
    /// The message an unstar is waiting on. The row stays where it is until the
    /// store answers, because the row is what the store holds.
    pub pending: Option<String>,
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

    /// The store answered a star change. The row goes only when the store says
    /// the star is gone, and only for the message that was asked about.
    pub fn settled(&mut self, message_id: &str, starred: bool) {
        if self.pending.as_deref() != Some(message_id) {
            return;
        }
        self.pending = None;
        if !starred {
            self.remove_by_id(message_id);
        }
    }

    /// Drop the row for one message, wherever it sits in the list.
    pub fn remove_by_id(&mut self, message_id: &str) {
        if let Some(index) = self
            .hits
            .iter()
            .position(|hit| hit.message.id == message_id)
        {
            self.hits.remove(index);
            self.selected = self.selected.min(self.hits.len().saturating_sub(1));
        }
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
            // A full page is not the whole account: the same sentence the search
            // results use, because it is the same situation.
            n if n >= LIMIT as usize => {
                format!("the first {n} starred messages, there may be more")
            }
            1 => "1 starred message".into(),
            n => format!("{n} starred messages"),
        }
    }

    /// The card's lines, for a frame with `rows` of them to fill. The list says
    /// its own keys, so the window has to leave room for them: a page of hits
    /// drawn to the bottom of the card would push the key line off it.
    fn lines_within(&self, width: usize, rows: usize, s: &Skin) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            format!(" {}", truncate(&self.summary(), width)),
            Style::default().fg(s.dim.into()),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(s.line.into()),
        )));

        if self.hits.is_empty() {
            if !self.loading && self.error.is_none() {
                // The line says how a message gets starred. It used to name no
                // key, because starring from the thread was not built then; it
                // is built, so the hint is true and a person who has never
                // starred anything can find out how.
                out.push(Line::from(Span::styled(
                    " nothing is starred on this device yet",
                    Style::default().fg(s.faint.into()),
                )));
                out.push(Line::from(Span::styled(
                    " s in a thread stars the message under the cursor",
                    Style::default().fg(s.faint.into()),
                )));
            }
            return out;
        }

        // The summary, the rule and the key line are not the list, so the page is
        // what is left of the card after them.
        let page = VISIBLE.min(rows.saturating_sub(3)).max(1);
        let start = self.selected.saturating_sub(page - 1);
        for (index, hit) in self.hits.iter().enumerate().skip(start).take(page) {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(s.paper.into())
                    .bg(s.accent.into())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(s.text.into())
            };
            // A starred message may be a photo with no caption, and "[no text]"
            // says the wrong thing about it: it has no words, not no message.
            // The words are the ones the thread draws, flattened to one row, so a
            // starred photo says "[photo]" and a starred paragraph with newlines
            // in it does not break the list.
            let words = crate::ui::body_text(&hit.message);
            // The words get the room left after the name that is drawn, not
            // after the name the chat has: a long name is cut to its column, and
            // measuring the words against the whole of it used to take columns
            // from them and cut the row short for no reason.
            let name = truncate(&hit.chat_name, 18);
            let room = width.saturating_sub(name.chars().count() + 6);
            let text = joney_protocol::one_line(&words, room);
            out.push(Line::from(vec![
                Span::styled(format!(" {name} "), style),
                Span::styled(text, style),
            ]));
        }
        // The list owns the keyboard while it is up, so it says what the keys do
        // rather than leaving the composer's line to claim them.
        out.push(Line::from(Span::styled(
            " \u{2191}\u{2193} choose \u{00b7} enter opens \u{00b7} u unstar \u{00b7} esc closes",
            Style::default().fg(s.dim.into()),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin) {
        let width = 64.min(area.width);
        let rows = area.height.saturating_sub(2) as usize;
        let lines = self.lines_within(width.saturating_sub(2) as usize, rows, s);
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

        let inner = card(buf, rect, "starred", s);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use joney_protocol::Message;

    #[test]
    fn an_empty_list_says_how_a_message_gets_starred() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        // The card used to say nothing about the key, because starring from the
        // thread was not built then. It is built, so the line names it: a person
        // who has never starred anything needs to know how.
        let mut list = Starred::loading();
        list.set_hits(Vec::new());
        let drawn = text_of(&list, 70, 20, s);
        assert!(drawn.contains("nothing is starred"), "{drawn}");
        assert!(
            drawn.contains("s in a thread stars the message under the cursor"),
            "the card says how to star one: {drawn}"
        );
    }

    #[test]
    fn a_starred_photo_says_what_it_is_instead_of_no_text() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut photo = Message::new("m1", "a@s.whatsapp.net", 1);
        photo.kind = joney_protocol::MessageKind::Image;
        let mut list = Starred::loading();
        list.set_hits(vec![SearchHit {
            chat_jid: "a@s.whatsapp.net".into(),
            chat_name: "Aarav".into(),
            message: photo,
        }]);
        let drawn = text_of(&list, 70, 20, s);
        assert!(drawn.contains("[photo]"), "a starred photo says so: {drawn}");
        assert!(!drawn.contains("[no text]"), "{drawn}");

        // Words with a newline in them are still one row: a starred paragraph
        // must not push the other starred messages off the list.
        let mut list = Starred::loading();
        list.set_hits(vec![hit("m2", "b@s.whatsapp.net", "one\ntwo\nthree")]);
        let drawn = text_of(&list, 70, 20, s);
        let rows: Vec<&str> = drawn
            .lines()
            .filter(|row| row.contains("one") || row.contains("two") || row.contains("three"))
            .collect();
        assert_eq!(rows.len(), 1, "one row, not three: {drawn}");
        assert!(rows[0].contains("one two three"), "{drawn}");
    }

    /// A long chat name is cut to its column, so the words are measured against
    /// the room that is actually left. Measuring them against the whole name
    /// used to cut the row short and leave a gap after it.
    #[test]
    fn a_long_chat_name_does_not_take_room_from_the_words() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut message = Message::new("m1", "a@s.whatsapp.net", 1);
        message.text = Some(String::from("the words all fit here"));
        let mut list = Starred::loading();
        list.set_hits(vec![SearchHit {
            chat_jid: "a@s.whatsapp.net".into(),
            chat_name: "A group with a very long name indeed".into(),
            message,
        }]);
        let drawn = text_of(&list, 70, 20, s);
        assert!(
            drawn.contains("all fit here"),
            "the name is cut, the words are not: {drawn}"
        );
    }

    fn hit(id: &str, chat: &str, text: &str) -> SearchHit {
        let mut message = Message::new(id, chat, 1);
        message.text = Some(text.into());
        SearchHit {
            chat_jid: chat.into(),
            chat_name: "Aarav".into(),
            message,
        }
    }

    fn text_of(list: &Starred, width: u16, height: u16, s: &Skin) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        list.draw(&mut buf, Rect::new(0, 0, width, height), s);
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
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let list = Starred::loading();
        assert_eq!(list.summary(), "asking the store…");
        assert!(text_of(&list, 70, 20, s).contains("asking the store"));    }

    /// An unstar holds its row until the store answers, and then drops exactly
    /// the row that was asked about.
    #[test]
    fn a_starred_row_waits_for_the_store_before_it_goes() {
        let mut list = Starred::loading();
        list.set_hits(vec![
            hit("m1", "a@s.whatsapp.net", "one"),
            hit("m2", "b@s.whatsapp.net", "two"),
        ]);
        list.pending = Some(String::from("m1"));

        list.settled("m2", false);
        assert_eq!(list.hits.len(), 2, "another message's answer is not this row's");
        assert_eq!(list.pending.as_deref(), Some("m1"), "and it is still waiting");

        list.settled("m1", false);
        assert_eq!(list.hits.len(), 1, "the store says the star is gone");
        assert_eq!(list.hits[0].message.id, "m2");
        assert!(list.pending.is_none());
    }

    /// A change the store refused leaves the row where it was.
    #[test]
    fn a_refused_change_keeps_the_row() {
        let mut list = Starred::loading();
        list.set_hits(vec![hit("m1", "a@s.whatsapp.net", "one")]);
        list.pending = Some(String::from("m1"));
        list.settled("m1", true);
        assert_eq!(list.hits.len(), 1, "still starred, still on the list");
        assert!(list.pending.is_none(), "and nothing is being waited on");
    }

    /// The list is asked for in one page. A page that comes back full is not
    /// proof that the account holds no more, so the summary says which page it
    /// is rather than counting it as everything.
    #[test]
    fn a_full_page_says_there_may_be_more() {
        let mut list = Starred::loading();
        list.set_hits(vec![hit("m1", "a@s.whatsapp.net", "one"); LIMIT as usize]);
        assert_eq!(
            list.summary(),
            "the first 100 starred messages, there may be more"
        );

        let mut few = Starred::loading();
        few.set_hits(vec![hit("m1", "a@s.whatsapp.net", "one"); 3]);
        assert_eq!(few.summary(), "3 starred messages", "a short page is all of it");
    }

    #[test]
    fn an_empty_list_says_how_to_put_something_in_it() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut list = Starred::loading();
        list.set_hits(Vec::new());
        assert_eq!(list.summary(), "nothing is starred on this device");
        let drawn = text_of(&list, 70, 20, s);
        assert!(drawn.contains("nothing is starred"), "{drawn}");
        assert!(drawn.contains("nothing is starred"), "{drawn}");
    }

    #[test]
    fn a_starred_message_shows_its_chat_and_its_text() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut list = Starred::loading();
        list.set_hits(vec![hit("m1", "a@s.whatsapp.net", "the invoice is late")]);
        assert_eq!(list.summary(), "1 starred message");
        let drawn = text_of(&list, 70, 20, s);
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
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut list = Starred::loading();
        list.set_error("the store could not be read".into());
        assert_eq!(list.summary(), "the store could not be read");
        assert!(text_of(&list, 70, 20, s).contains("could not be read"));    }
}
