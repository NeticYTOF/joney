//!
//! Search over the messages this device holds (ui-spec 10.6).
//!
//! The scope line is the point of the screen. Search covers what has been
//! synced here, not the phone's whole history, so the footer says how many
//! messages were looked at rather than implying it looked at everything.

use joney_protocol::{Command, SearchHit};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette};

/// How many hits are on screen at once. The rest are reachable by moving the
/// selection; a box taller than this hides the frame it sits on.
pub const VISIBLE: usize = 8;

/// How many matches the box asks for at most. A full list of these is not the
/// whole of what is there, and the footer says so.
pub const SEARCH_LIMIT: u32 = 50;

/// One search, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct Search {
    pub query: String,
    pub hits: Vec<SearchHit>,
    pub selected: usize,
    /// How many messages the daemon looked at, once it has answered.
    pub searched: Option<u64>,
    /// The chat this search is scoped to, if it was opened from a thread.
    pub in_chat: Option<String>,
    /// True between sending the query and the answer.
    pub waiting: bool,
}

impl Search {
    /// A search, scoped to `in_chat` when it was opened from a thread.
    pub fn new(in_chat: Option<String>) -> Search {
        Search {
            in_chat,
            ..Default::default()
        }
    }

    pub fn push(&mut self, ch: char) {
        self.query.push(ch);
        self.selected = 0;
        self.waiting = true;
    }

    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
        // An empty box is not a search. The hits under it were the answer to
        // words that are no longer there, and enter on one would open a message
        // the query does not match, so they go with the words.
        if self.query.trim().is_empty() {
            self.hits.clear();
            self.waiting = false;
            return;
        }
        self.waiting = true;
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.hits.len() {
            self.selected += 1;
        }
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// The command this query needs. Nothing is asked for an empty query: every
    /// message would match it, which is not a search.
    pub fn command(&self) -> Option<Command> {
        let query = self.query.trim().to_string();
        if query.is_empty() {
            return None;
        }
        Some(match &self.in_chat {
            Some(jid) => Command::SearchInChat {
                chat_jid: jid.clone(),
                query,
                limit: SEARCH_LIMIT,
            },
            None => Command::SearchAll {
                query,
                chats: SEARCH_LIMIT,
            },
        })
    }

    /// Take an answer. The selection is clamped, because a shorter list must not
    /// leave the cursor past its end.
    pub fn set_hits(&mut self, hits: Vec<SearchHit>, searched: Option<u64>) {
        self.hits = hits;
        self.searched = searched;
        self.waiting = false;
        self.selected = self.selected.min(self.hits.len().saturating_sub(1));
    }

    /// Drop every hit from a chat that has left the account. The rows were
    /// messages in it, and a chat that is gone has no messages to open.
    pub fn forget_chat(&mut self, chat_jid: &str) {
        self.hits.retain(|hit| hit.chat_jid != chat_jid);
        self.selected = self.selected.min(self.hits.len().saturating_sub(1));
    }

    /// Drop the hit for a message that changed under the box, and mark the box
    /// as asking again. An edit rewrites the words a hit was showing, and a
    /// revoke or a delete takes them away, so the row is no longer what the
    /// message says. The answer brings it back with the new words when they
    /// still match the query.
    pub fn forget(&mut self, message_id: &str) {
        if let Some(index) = self
            .hits
            .iter()
            .position(|hit| hit.message.id == message_id)
        {
            self.hits.remove(index);
            self.selected = self.selected.min(self.hits.len().saturating_sub(1));
        }
        self.waiting = true;
    }

    pub fn selected_hit(&self) -> Option<&SearchHit> {
        self.hits.get(self.selected)
    }

    /// The footer: what was searched, or what to do.
    pub fn footer(&self) -> String {
        if self.query.trim().is_empty() {
            return "type to search".into();
        }
        if self.waiting {
            return "searching…".into();
        }
        let scope = match self.in_chat {
            Some(_) => "in this chat".to_string(),
            None => match self.searched {
                Some(n) => format!("in {n} messages on this device"),
                None => "on this device".to_string(),
            },
        };
        if self.hits.is_empty() {
            format!("nothing matches \"{}\" {scope}", self.query.trim())
        } else if self.hits.len() as u32 >= SEARCH_LIMIT {
            // A full list is the most the box asked for, not everything there
            // is: saying "50 matches" would tell a person that is all of them.
            format!(
                "the first {} matches {scope}, there may be more",
                self.hits.len()
            )
        } else {
            format!("{} matches {scope}", self.hits.len())
        }
    }

    fn lines(&self, width: usize, rows: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(vec![
            Span::styled(" ", Style::default()),
            Span::styled(
                if self.query.is_empty() {
                    "type to search".to_string()
                } else {
                    self.query.clone()
                },
                Style::default()
                    .fg(if self.query.is_empty() {
                        palette::FAINT
                    } else {
                        palette::TEXT
                    })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if self.waiting { "|" } else { "" },
                Style::default().fg(palette::ACCENT),
            ),
        ]));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(palette::LINE),
        )));

        // The query line, the rule, the footer and the key line are not the hits,
        // so the page is what is left of the box after them. The box owns the
        // keyboard while it is up, so it says what the keys do: a list of hits
        // with only a scope line under it left a person guessing that enter opens
        // one and esc leaves.
        let page = VISIBLE.min(rows.saturating_sub(4)).max(1);
        let start = self.selected.saturating_sub(page - 1);
        for (index, hit) in self.hits.iter().enumerate().skip(start).take(page) {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(palette::GROUND)
                    .bg(palette::ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette::TEXT)
            };
            // A hit row is one line, and the message it names may be a photo
            // with no caption or a paragraph with newlines in it. The words are
            // the same ones the thread draws, flattened to one line, so a photo
            // hit says "[photo]" instead of leaving an empty row beside the
            // chat's name.
            let words = crate::ui::body_text(&hit.message);
            let room = width.saturating_sub(hit.chat_name.chars().count() + 6);
            let text = joney_protocol::one_line(&words, room);
            out.push(Line::from(vec![
                Span::styled(format!(" {} ", hit.chat_name), style),
                Span::styled(text, style),
            ]));
        }
        if self.hits.is_empty() {
            out.push(Line::from(""));
        }

        out.push(Line::from(Span::styled(
            format!(" {}", self.footer()),
            Style::default().fg(palette::DIM),
        )));
        out.push(Line::from(Span::styled(
            " \u{2191}\u{2193} choose \u{00b7} enter opens \u{00b7} esc closes",
            Style::default().fg(palette::ACCENT_DIM),
        )));
        out
    }

    /// Draw the search box, centred over the frame.
    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 64.min(area.width);
        let rows = area.height.saturating_sub(2) as usize;
        let lines = self.lines(width.saturating_sub(2) as usize, rows);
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

        let block = overlay_block("search");
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use joney_protocol::Message;

    /// Emptying the box empties the results. A list still sitting under "type to
    /// search" is an answer to a question nobody is asking, and enter on it would
    /// open a message the query no longer matches.
    #[test]
    fn emptying_the_box_drops_the_hits() {
        let mut search = Search::new(None);
        for c in "hi".chars() {
            search.push(c);
        }
        search.set_hits(vec![hit("m1", "c@s.whatsapp.net", "hi there")], Some(1));
        assert_eq!(search.hits.len(), 1, "the answer is there to start with");

        search.backspace();
        search.backspace();
        assert!(search.query.is_empty(), "the box is empty");
        assert!(search.hits.is_empty(), "the results went with the words");
        assert!(
            search.selected_hit().is_none(),
            "so enter has nothing to open"
        );
        assert!(!search.waiting, "and nothing is being waited for");
    }

    /// A list as long as the box asked for is not everything there is, and the
    /// footer must not say it is: "50 matches" reads as all of them.
    #[test]
    fn a_full_list_says_there_may_be_more() {
        let mut search = Search::new(None);
        for c in "hi".chars() {
            search.push(c);
        }
        search.set_hits(
            (0..SEARCH_LIMIT)
                .map(|i| hit(&format!("m{i}"), "c@s.whatsapp.net", "hi there"))
                .collect(),
            Some(500),
        );
        let footer = search.footer();
        assert!(
            footer.contains("the first 50 matches"),
            "a full list says it is the first of them: {footer}"
        );
        assert!(
            footer.contains("there may be more"),
            "and that more may be there: {footer}"
        );

        // A short list is all of it, and says so plainly.
        search.set_hits(vec![hit("m1", "c@s.whatsapp.net", "hi there")], Some(500));
        assert_eq!(
            search.footer(),
            "1 matches in 500 messages on this device",
            "a list shorter than the limit is the whole answer"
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

    #[test]
    fn a_photo_hit_says_what_it_is_instead_of_leaving_an_empty_row() {
        let mut photo = Message::new("m1", "a@s.whatsapp.net", 1);
        photo.kind = joney_protocol::MessageKind::Image;
        let mut search = Search::new(None);
        search.push('p');
        search.set_hits(
            vec![SearchHit {
                chat_jid: "a@s.whatsapp.net".into(),
                chat_name: "Aarav".into(),
                message: photo,
            }],
            Some(1),
        );
        let rows: Vec<String> = search
            .lines(60, usize::MAX)
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        let all = rows.join("\n");
        assert!(all.contains("[photo]"), "a photo hit says so: {all}");

        // Words with a newline in them are still one row: a hit that broke the
        // list into three lines would push the other hits off it.
        let mut many = hit("m2", "b@s.whatsapp.net", "one\ntwo\nthree");
        many.chat_name = String::from("B");
        search.set_hits(vec![many], Some(1));
        let rows = search.lines(60, usize::MAX);
        let hit_rows: Vec<String> = rows
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .filter(|row| row.contains("one"))
            .collect();
        assert_eq!(hit_rows.len(), 1, "one row, not three: {rows:?}");
        assert!(
            hit_rows[0].contains("one two three"),
            "and the words are all on it: {hit_rows:?}"
        );
    }

    #[test]
    fn an_empty_query_asks_for_nothing_and_says_so() {
        let search = Search::new(None);
        assert!(search.command().is_none(), "every message would match");
        assert_eq!(search.footer(), "type to search");
    }

    #[test]
    fn a_query_is_scoped_to_the_chat_it_was_opened_from_or_to_the_device() {
        let mut scoped = Search::new(Some("a@s.whatsapp.net".into()));
        scoped.push('h');
        scoped.push('i');
        match scoped.command() {
            Some(Command::SearchInChat { chat_jid, query, .. }) => {
                assert_eq!(chat_jid, "a@s.whatsapp.net");
                assert_eq!(query, "hi");
            }
            other => panic!("{other:?}"),
        }

        let mut everywhere = Search::new(None);
        everywhere.push('h');
        assert!(matches!(
            everywhere.command(),
            Some(Command::SearchAll { .. })
        ));
    }

    /// The box owns the keyboard while it is up, so it says what the keys do, and
    /// a full page of hits still shows them: the list drew eight rows whatever the
    /// frame had room for.
    #[test]
    fn the_box_says_its_keys_and_keeps_them_on_a_full_page() {
        let mut search = Search::new(None);
        search.push('m');
        search.set_hits(
            (0..20)
                .map(|i| joney_protocol::SearchHit {
                    chat_jid: String::from("c@s.whatsapp.net"),
                    chat_name: String::from("Meera"),
                    message: joney_protocol::Message::new(
                        format!("m{i}"),
                        "c@s.whatsapp.net",
                        i as i64,
                    ),
                })
                .collect(),
            Some(20),
        );
        for _ in 0..19 {
            search.down();
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, 64, 16));
        search.draw(&mut buf, Rect::new(0, 0, 64, 16));
        let mut drawn = String::new();
        for y in 0..16 {
            for x in 0..64 {
                drawn.push_str(buf[(x, y)].symbol());
            }
            drawn.push('\n');
        }
        for row in drawn.lines() {
            println!("|{row}|");
        }
        assert!(drawn.contains("esc closes"), "the keys: {drawn}");
        assert!(drawn.contains("matches"), "and the scope: {drawn}");
    }

    #[test]
    fn the_footer_states_the_scope_in_messages() {
        let mut search = Search::new(None);
        search.push('x');
        assert_eq!(search.footer(), "searching…", "before the answer arrives");
        search.set_hits(
            vec![hit("m1", "a@s.whatsapp.net", "x marks the spot")],
            Some(12480),
        );
        assert_eq!(search.footer(), "1 matches in 12480 messages on this device");
        search.set_hits(Vec::new(), Some(12480));
        assert_eq!(
            search.footer(),
            "nothing matches \"x\" in 12480 messages on this device"
        );
    }

    #[test]
    fn the_selection_moves_within_the_hits_and_is_clamped_when_they_shrink() {
        let mut search = Search::new(None);
        search.push('x');
        search.set_hits(
            vec![
                hit("m1", "a@s.whatsapp.net", "one"),
                hit("m2", "a@s.whatsapp.net", "two"),
            ],
            Some(10),
        );
        search.down();
        assert_eq!(search.selected, 1);
        search.down();
        assert_eq!(search.selected, 1, "there is nothing below the last hit");
        assert_eq!(
            search.selected_hit().map(|h| h.message.id.as_str()),
            Some("m2")
        );
        search.set_hits(vec![hit("m1", "a@s.whatsapp.net", "one")], Some(10));
        assert_eq!(search.selected, 0, "a shorter list pulls the cursor back");
        search.up();
        assert_eq!(search.selected, 0);
    }

    #[test]
    fn the_box_draws_the_query_the_hits_and_the_scope() {
        let mut search = Search::new(None);
        for ch in "invoice".chars() {
            search.push(ch);
        }
        search.set_hits(
            vec![hit("m1", "a@s.whatsapp.net", "the invoice is late")],
            Some(42),
        );
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 24));
        search.draw(&mut buf, Rect::new(0, 0, 80, 24));
        let mut text = String::new();
        for y in 0..24u16 {
            for x in 0..80u16 {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("search"), "the title: {text}");
        assert!(text.contains("invoice"), "the query: {text}");
        assert!(text.contains("the invoice is late"), "the hit: {text}");
        assert!(text.contains("42 messages"), "the scope: {text}");
    }
}
