//!
//! Voting on a poll. A poll is a message with a question and a list of answers,
//! and WhatsApp lets you pick as many as the poll allows; picking none and
//! pressing enter is how a vote is taken back.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette, truncate};

/// One answer, as the picker holds it.
#[derive(Debug, Clone)]
pub struct PollRow {
    pub name: String,
    pub votes: u32,
    pub picked: bool,
}

/// The picker, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct PollPicker {
    /// The poll message.
    pub message_id: String,
    pub question: String,
    pub options: Vec<PollRow>,
    /// Which answer the cursor is on.
    pub selected: usize,
    /// How many answers WhatsApp will take from one person.
    pub max: u32,
}

impl PollPicker {
    pub fn new(message_id: String, poll: &joney_protocol::Poll) -> PollPicker {
        let options = poll
            .options
            .iter()
            .map(|option| PollRow {
                name: option.name.clone(),
                votes: option.votes,
                picked: poll.my_votes.iter().any(|vote| vote == &option.name),
            })
            .collect();
        PollPicker {
            message_id,
            question: poll.question.clone(),
            options,
            selected: 0,
            // A poll that says nothing about a limit takes one answer, which is
            // what WhatsApp's own polls default to.
            max: poll.max_answers.max(1),
        }
    }

    pub fn next(&mut self) {
        if self.selected + 1 < self.options.len() {
            self.selected += 1;
        }
    }

    pub fn prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// Pick or unpick the answer under the cursor. A poll that takes one answer
    /// replaces the one already picked; a poll that takes several refuses to add
    /// past its limit rather than silently dropping somebody else's choice.
    /// Returns false when the press changed nothing.
    pub fn toggle(&mut self) -> bool {
        let Some(row) = self.options.get(self.selected) else {
            return false;
        };
        if row.picked {
            self.options[self.selected].picked = false;
            return true;
        }
        let picked = self.options.iter().filter(|row| row.picked).count() as u32;
        if picked >= self.max {
            if self.max == 1 {
                for row in &mut self.options {
                    row.picked = false;
                }
            } else {
                return false;
            }
        }
        self.options[self.selected].picked = true;
        true
    }

    /// The answers this vote carries. Empty means the vote is taken back.
    pub fn chosen(&self) -> Vec<String> {
        self.options
            .iter()
            .filter(|row| row.picked)
            .map(|row| row.name.clone())
            .collect()
    }

    fn lines(&self, width: usize, rows: usize) -> Vec<Line<'static>> {
        let mut out = vec![Line::from(Span::styled(
            format!(" {}", truncate(&self.question, width.saturating_sub(2))),
            Style::default().fg(palette::TEXT),
        ))];
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(palette::LINE),
        )));
        // The card is only as tall as the frame allows and a poll can carry
        // twelve answers, so the list is a window that follows the cursor. It
        // used to draw every answer from the top: the cursor walked below the
        // bottom of the card, and the two lines under the list - the one that
        // says no count is drawn, and the keys - were clipped off with it.
        let fixed = 4;
        let total = self.options.len();
        let note = usize::from(total > rows.saturating_sub(fixed));
        let visible = rows.saturating_sub(fixed + note).max(1);
        let start = if self.selected < visible {
            0
        } else {
            self.selected + 1 - visible
        };
        let end = (start + visible).min(total);
        for (index, row) in self.options.iter().enumerate().take(end).skip(start) {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(palette::GROUND)
                    .bg(palette::ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette::TEXT)
            };
            let mark = if row.picked { "[x]" } else { "[ ]" };
            // No count is drawn: a linked device is never told how many votes an
            // option has, so "0 votes" would be a claim this client cannot make.
            out.push(Line::from(vec![
                Span::styled(format!(" {mark} "), style),
                Span::styled(truncate(&row.name, width.saturating_sub(16)), style),
            ]));
        }
        if note == 1 {
            let not_shown = total.saturating_sub(end - start);
            out.push(Line::from(Span::styled(
                format!(
                    " {}",
                    crate::ui::counted(not_shown, "more option", "more options")
                ),
                Style::default().fg(palette::FAINT),
            )));
        }
        out.push(Line::from(Span::styled(
            " this device is not told the vote counts",
            Style::default().fg(palette::FAINT),
        )));
        out.push(Line::from(Span::styled(
            format!(
                " space picks · enter sends · esc closes · {} of {}",
                self.chosen().len(),
                self.max
            ),
            Style::default().fg(palette::DIM),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 52.min(area.width);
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

        let block = overlay_block("poll");
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poll(max_answers: u32, my_votes: &[&str]) -> joney_protocol::Poll {
        joney_protocol::Poll {
            question: String::from("where do we eat"),
            options: vec![
                joney_protocol::PollOption {
                    name: String::from("thai"),
                    votes: 2,
                    voters: None,
                },
                joney_protocol::PollOption {
                    name: String::from("dosa"),
                    votes: 1,
                    voters: None,
                },
            ],
            max_answers,
            my_votes: my_votes.iter().map(|v| v.to_string()).collect(),
        }
    }

    #[test]
    fn the_card_does_not_claim_a_vote_count_it_was_never_told() {
        let poll = joney_protocol::Poll {
            question: String::from("which day"),
            options: vec![
                joney_protocol::PollOption {
                    name: String::from("friday"),
                    votes: 0,
                    voters: None,
                },
                joney_protocol::PollOption {
                    name: String::from("saturday"),
                    votes: 0,
                    voters: None,
                },
            ],
            my_votes: Vec::new(),
            max_answers: 1,
        };
        let picker = PollPicker::new(String::from("m1"), &poll);
        let card = drawn(&picker, 60, 20);
        assert!(
            !card.contains("0 votes"),
            "a count this device was never told is not drawn: {card}"
        );
        assert!(
            card.contains("not told the vote counts"),
            "and the card says why there is no count: {card}"
        );
    }

    /// The card is only as tall as the frame allows, and a poll can carry twelve
    /// answers. Without a window the cursor walked below the bottom of the card
    /// and the lines under the list went with it.
    #[test]
    fn a_poll_with_more_answers_than_rows_keeps_the_cursor_and_the_keys() {
        let names = [
            "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
            "eleven", "twelve",
        ];
        // Twelve answers, the most WhatsApp takes on a poll.
        let twelve = joney_protocol::Poll {
            question: String::from("where do we eat"),
            options: names
                .iter()
                .map(|name| joney_protocol::PollOption {
                    name: String::from(*name),
                    votes: 0,
                    voters: None,
                })
                .collect(),
            max_answers: 1,
            my_votes: Vec::new(),
        };
        let mut picker = PollPicker::new("m1".into(), &twelve);
        for _ in 0..11 {
            picker.next();
        }
        let card = drawn(&picker, 64, 16);
        for row in card.lines() {
            println!("|{row}|");
        }
        assert!(card.contains("twelve"), "the cursor is on screen: {card}");
        assert!(card.contains("esc closes"), "and the keys: {card}");
        assert!(
            card.contains("more option"),
            "and the answers it cannot show are counted: {card}"
        );

        // A tall frame fits all twelve, so the window must not have scrolled: a
        // page that always shows the last rows is a different bug from one that
        // clips, and both are worth a frame.
        let tall = drawn(&picker, 64, 40);
        assert!(tall.contains("one"), "the first answer is on screen: {tall}");
        assert!(
            !tall.contains("more option"),
            "and nothing is counted as hidden when it is not: {tall}"
        );
    }

    fn drawn(picker: &PollPicker, width: u16, height: u16) -> String {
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
    fn the_picker_draws_the_question_and_the_answers_and_says_what_it_is_not_told() {
        let picker = PollPicker::new("m1".into(), &poll(1, &["thai"]));
        let text = drawn(&picker, 60, 12);
        assert!(text.contains("where do we eat"), "{text}");
        assert!(text.contains("thai"), "{text}");
        assert!(
            !text.contains("votes"),
            "no count is drawn, because this device is never told one: {text}"
        );
        assert!(text.contains("[x]"), "the vote already cast is marked: {text}");
        assert!(text.contains("1 of 1"), "{text}");
    }

    #[test]
    fn a_one_answer_poll_replaces_the_pick_and_a_several_answer_poll_adds() {
        let mut one = PollPicker::new("m1".into(), &poll(1, &["thai"]));
        one.selected = 1;
        assert!(one.toggle());
        assert_eq!(one.chosen(), vec![String::from("dosa")], "the pick moved");

        let mut several = PollPicker::new("m1".into(), &poll(2, &[]));
        several.toggle();
        several.selected = 1;
        assert!(several.toggle());
        assert_eq!(several.chosen().len(), 2, "both are picked");
        several.selected = 0;
        assert!(several.toggle(), "and one can be unpicked again");
        assert_eq!(several.chosen(), vec![String::from("dosa")]);
    }

    #[test]
    fn a_poll_that_is_full_refuses_one_more_answer() {
        let full = joney_protocol::Poll {
            question: String::from("where do we eat"),
            options: vec![
                joney_protocol::PollOption {
                    name: String::from("thai"),
                    votes: 2,
                    voters: None,
                },
                joney_protocol::PollOption {
                    name: String::from("dosa"),
                    votes: 1,
                    voters: None,
                },
                joney_protocol::PollOption {
                    name: String::from("idli"),
                    votes: 0,
                    voters: None,
                },
            ],
            max_answers: 2,
            my_votes: vec![String::from("thai"), String::from("dosa")],
        };
        let mut picker = PollPicker::new("m1".into(), &full);
        picker.selected = 2;
        assert!(!picker.toggle(), "two are picked and two is the limit");
        assert_eq!(picker.chosen().len(), 2);

        // Unpicking one makes room for the third.
        picker.selected = 0;
        assert!(picker.toggle());
        picker.selected = 2;
        assert!(picker.toggle(), "there is room now");
        assert_eq!(picker.chosen().len(), 2);
    }

    #[test]
    fn taking_every_pick_off_leaves_an_empty_vote() {
        let mut picker = PollPicker::new("m1".into(), &poll(1, &["thai"]));
        assert!(picker.toggle(), "the same answer unpicks");
        assert!(picker.chosen().is_empty(), "which is a vote taken back");
    }
}
