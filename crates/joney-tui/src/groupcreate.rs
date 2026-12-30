//! Making a group: a name, and the people to put in it.
//!
//! Two fields and a tab between them. The numbers are split on commas and spaces
//! and sent as they were typed; a number that is not a number is refused by the
//! sidecar with its own sentence, so this card does not pretend to know which
//! strings WhatsApp will accept.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::overlay::wrap;
use crate::tile::centred;
use crate::themes::Skin;
use crate::ui::{card, truncate};

/// Which field the keys go into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Field {
    #[default]
    Name,
    People,
}

/// Split what a person typed into the numbers to add: on commas and spaces, with
/// empty entries dropped, so a trailing comma is not a person. One place does
/// this, because the new-group card and the group card's add prompt both need it.
pub fn split_people(text: &str) -> Vec<String> {
    text.split([',', ' '])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// The card, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct GroupCreate {
    pub name: String,
    pub people: String,
    pub field: Field,
    pub error: Option<String>,
}

impl GroupCreate {
    pub fn new() -> GroupCreate {
        GroupCreate::default()
    }

    pub fn type_char(&mut self, c: char) {
        match self.field {
            Field::Name => self.name.push(c),
            Field::People => self.people.push(c),
        }
        self.error = None;
    }

    pub fn backspace(&mut self) {
        match self.field {
            Field::Name => {
                self.name.pop();
            }
            Field::People => {
                self.people.pop();
            }
        }
        self.error = None;
    }

    pub fn tab(&mut self) {
        self.field = match self.field {
            Field::Name => Field::People,
            Field::People => Field::Name,
        };
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }

    /// The people to add, split on commas and spaces. Empty entries are dropped,
    /// so a trailing comma is not a person.
    pub fn participants(&self) -> Vec<String> {
        split_people(&self.people)
    }

    /// Whether there is enough to make a group: a name and at least one person.
    pub fn can_create(&self) -> bool {
        !self.name.trim().is_empty() && !self.participants().is_empty()
    }

    fn lines(&self, width: usize, s: &Skin) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            " a group needs a name and at least one person",
            Style::default().fg(s.dim.into()),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(s.line.into()),
        )));

        let mark = |chosen: bool| {
            if chosen {
                "▸"
            } else {
                " "
            }
        };
        let name = if self.name.is_empty() {
            " name".to_string()
        } else {
            format!(" name {}", self.name)
        };
        out.push(Line::from(Span::styled(
            format!(
                "{}{}",
                mark(self.field == Field::Name),
                truncate(&name, width.saturating_sub(1))
            ),
            if self.field == Field::Name {
                Style::default().fg(s.text.into())
            } else {
                Style::default().fg(s.faint.into())
            },
        )));

        let people = if self.people.is_empty() {
            " people (numbers, separated by commas)".to_string()
        } else {
            format!(" people {}", self.people)
        };
        // The people field is a list of numbers and a group can carry fifty of
        // them, so the field shows the first few lines and says the rest is there.
        // Wrapping it with no limit pushed the card's own keys off the bottom of a
        // 64x16 frame, which left a person typing numbers with no way to create
        // the group or cancel it on screen.
        const PEOPLE_LINES: usize = 3;
        let mut wrapped = wrap(&people, width);
        let cut = wrapped.len() > PEOPLE_LINES;
        wrapped.truncate(PEOPLE_LINES);
        let last = wrapped.len().saturating_sub(1);
        let room = width.saturating_sub(2);
        for (n, line) in wrapped.iter().enumerate() {
            // A run of numbers separated by commas has no space to break at, so
            // wrap hands back one line longer than the box and the row ran off the
            // edge with nothing to say it had. The end of it is what is being
            // typed, so the box shows the end and marks the cut at the start.
            let count = line.chars().count();
            let mut words = if count > room {
                format!(
                    "\u{2026}{}",
                    line.chars()
                        .skip(count - room)
                        .collect::<String>()
                        .trim_start_matches(',')
                )
            } else {
                line.clone()
            };
            if cut && n == last {
                let cut_line = truncate(&words, room);
                words = if cut_line.ends_with('\u{2026}') {
                    cut_line
                } else {
                    format!("{cut_line}\u{2026}")
                };
            }
            out.push(Line::from(Span::styled(
                format!("{}{}", mark(self.field == Field::People), words),
                if self.field == Field::People {
                    Style::default().fg(s.text.into())
                } else {
                    Style::default().fg(s.faint.into())
                },
            )));
        }

        let count = self.participants().len();
        if count > 0 {
            out.push(Line::from(Span::styled(
                format!(
                    " {count} {}",
                    if count == 1 { "person" } else { "people" }
                ),
                Style::default().fg(s.dim.into()),
            )));
        }
        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {}", truncate(error, width)),
                Style::default().fg(s.bad.into()),
            )));
        }
        out.push(Line::from(Span::styled(
            " tab next field · enter create · esc cancel",
            Style::default().fg(s.dim.into()),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin) {
        let width = 56.min(area.width);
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

        let inner = card(buf, rect, "new group", s);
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

    /// A group can carry fifty numbers, and the card is only as tall as the frame.
    /// The field used to wrap every line it was given, which pushed "enter create"
    /// and "esc cancel" off the bottom of a 64x16 frame.
    #[test]
    fn a_long_list_of_numbers_keeps_the_keys_and_says_the_rest_is_there() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCreate::new();
        card.field = Field::People;
        for c in "919988776655,".repeat(8).chars() {
            card.type_char(c);
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, 64, 16));
        card.draw(&mut buf, Rect::new(0, 0, 64, 16), s);
        let drawn = text(&buf, 64, 16);
        for row in drawn.lines() {
            println!("|{row}|");
        }
        assert!(drawn.contains("enter create"), "the keys: {drawn}");
        assert!(drawn.contains("esc cancel"), "both of them: {drawn}");
        assert!(drawn.contains('\u{2026}'), "and the cut is marked: {drawn}");
    }

    #[test]
    fn a_group_needs_a_name_and_somebody_to_put_in_it() {
        let mut card = GroupCreate::new();
        assert!(!card.can_create());
        for c in "the group".chars() {
            card.type_char(c);
        }
        assert!(!card.can_create(), "a name alone is not a group");
        card.tab();
        assert_eq!(card.field, Field::People);
        for c in "9199, 9188".chars() {
            card.type_char(c);
        }
        assert!(card.can_create());
        assert_eq!(card.participants(), vec!["9199", "9188"]);
    }

    #[test]
    fn separators_are_not_people() {
        let mut card = GroupCreate::new();
        card.tab();
        for c in " 9199 ,, 9188 , ".chars() {
            card.type_char(c);
        }
        assert_eq!(card.participants(), vec!["9199", "9188"]);
        assert!(
            !card.can_create(),
            "no name yet, whatever the people are"
        );
    }

    #[test]
    fn the_card_shows_both_fields_and_which_one_has_the_keys() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCreate::new();
        card.type_char('h');
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(drawn.contains("new group"), "{drawn}");
        assert!(drawn.contains("name h"), "{drawn}");
        assert!(drawn.contains("numbers, separated by commas"), "{drawn}");
        assert!(drawn.contains("tab next field"), "{drawn}");
    }

    #[test]
    fn a_failure_is_a_sentence_on_the_card() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCreate::new();
        card.set_error("a group name is at most 25 characters".into());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        assert!(text(&buf, 70, 24).contains("at most 25 characters"));
    }
}
