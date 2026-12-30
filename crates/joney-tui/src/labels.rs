//!
//! Labels (ui-spec 10.21): the account's own labels, and a filter over the chat
//! list.
//!
//! A label here is a filter, not a folder. Choosing one narrows the list to the
//! chats WhatsApp has put in that label and says so at the top of the list, so a
//! short list is never mistaken for a small account.

use joney_protocol::Label;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::themes::Skin;
use crate::ui::{card, truncate};

/// How many labels are on screen at once.
pub const VISIBLE: usize = 12;

/// The chooser, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct LabelPicker {
    pub labels: Vec<Label>,
    /// Which row is chosen. Row 0 is always "all chats", so the index into
    /// `labels` is one less than this.
    pub selected: usize,
    /// Why the list is empty, when it is empty because of a failure.
    pub error: Option<String>,
}

impl LabelPicker {
    pub fn new(labels: Vec<Label>) -> LabelPicker {
        LabelPicker {
            labels,
            selected: 0,
            error: None,
        }
    }

    /// Rows: "all chats" and then each label.
    pub fn len(&self) -> usize {
        self.labels.len() + 1
    }

    pub fn is_empty(&self) -> bool {
        self.labels.is_empty()
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.len() {
            self.selected += 1;
        }
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// The filter this row asks for: `None` is every chat, `Some("")` is a row
    /// that is not a label at all and should not be chosen.
    pub fn chosen(&self) -> Option<String> {
        if self.selected == 0 {
            return Some(String::new());
        }
        self.labels
            .get(self.selected - 1)
            .map(|label| label.id.clone())
    }

    /// The label under the cursor, when the cursor is on a label rather than on
    /// "all chats".
    pub fn current(&self) -> Option<&Label> {
        if self.selected == 0 {
            return None;
        }
        self.labels.get(self.selected - 1)
    }

    /// Where the cursor goes when the chooser opens on a given filter, so
    /// reopening it shows the filter that is in force.
    pub fn select_filter(&mut self, filter: Option<&str>) {
        self.selected = match filter {
            None => 0,
            Some(id) => self
                .labels
                .iter()
                .position(|label| label.id == id)
                .map(|index| index + 1)
                .unwrap_or(0),
        };
    }

    /// The box's lines for a frame with `rows` of them to fill. The box owns the
    /// keyboard while it is up, so it says what the keys do, and the list is what
    /// is left of the box after the title, the rule and those two lines.
    fn lines_within(&self, width: usize, frame_rows: usize, s: &Skin) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            format!(" {}", truncate("filter the list by label", width)),
            Style::default().fg(s.dim.into()),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(s.line.into()),
        )));

        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {error}"),
                Style::default().fg(s.bad.into()),
            )));
            return out;
        }

        let mut rows: Vec<(String, Option<&str>)> = vec![("all chats".to_string(), None)];
        for label in &self.labels {
            rows.push((label.name.clone(), Some(label.color.as_deref().unwrap_or(""))));
        }
        if self.labels.is_empty() {
            rows.push((
                "no labels on this account yet".to_string(),
                Some(""),
            ));
        }

        let page = VISIBLE.min(frame_rows.saturating_sub(4)).max(1);
        let start = self.selected.saturating_sub(page - 1);
        for (index, (name, colour)) in rows.iter().enumerate().skip(start).take(page) {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(s.paper.into())
                    .bg(s.accent.into())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(s.text.into())
            };
            let dot = match colour {
                Some(hex) if !hex.is_empty() => "● ",
                _ => "  ",
            };
            out.push(Line::from(vec![
                Span::styled(
                    format!(" {dot}"),
                    Style::default().fg(if chosen {
                        s.paper.into()
                    } else {
                        label_colour(colour.unwrap_or(""), s)
                    }),
                ),
                Span::styled(truncate(name, width.saturating_sub(4)), style),
            ]));
        }
        // Said on the box rather than left to a key row somewhere else: the
        // chooser has the keyboard while it is up, and a list of labels with no
        // keys on it left a person guessing how to filter by one or leave.
        out.push(Line::from(Span::styled(
            " \u{2191}\u{2193} choose \u{00b7} enter filters \u{00b7} esc closes",
            Style::default().fg(s.dim.into()),
        )));
        out.push(Line::from(Span::styled(
            " n new \u{00b7} r rename \u{00b7} d delete",
            Style::default().fg(s.dim.into()),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin) {
        let width = 48.min(area.width);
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

        let inner = card(buf, rect, "labels", s);
        Paragraph::new(lines).render(inner, buf);
    }
}

/// A label's colour from WhatsApp's own `#rrggbb`, or the dim grey the palette
/// uses when the label has none. An unreadable colour is treated as none rather
/// than guessed at.
fn label_colour(hex: &str, s: &Skin) -> ratatui::style::Color {
    let hex = hex.trim_start_matches('#');
    // Slicing by bytes is only safe on ASCII. A colour with any other character
    // in it is one this client cannot read, and slicing a character in half
    // would panic the whole screen over a label's colour.
    if hex.len() != 6 || !hex.is_ascii() {
        return s.dim.into();
    }
    let parse = |slice: &str| u8::from_str_radix(slice, 16).ok();
    match (parse(&hex[0..2]), parse(&hex[2..4]), parse(&hex[4..6])) {
        (Some(r), Some(g), Some(b)) => ratatui::style::Color::Rgb(r, g, b),
        _ => s.dim.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(id: &str, name: &str, colour: Option<&str>) -> Label {
        Label {
            id: id.into(),
            name: name.into(),
            color: colour.map(str::to_string),
        }
    }

    #[test]
    fn a_colour_that_is_not_ascii_hex_is_drawn_dim_rather_than_panicking() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        // Six bytes, but not six characters: this is what a malformed colour
        // from the other side could look like, and slicing it would panic.
        assert_eq!(label_colour("ééé", s), s.dim.into());        assert_eq!(label_colour("#ééé", s), s.dim.into());        // A real colour still reads.
        assert_eq!(
            label_colour("#ff8800", s),
            ratatui::style::Color::Rgb(255, 136, 0)
        );
    }

    fn drawn(picker: &LabelPicker, width: u16, height: u16, s: &Skin) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        picker.draw(&mut buf, Rect::new(0, 0, width, height), s);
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
    fn the_first_row_is_every_chat_and_the_rest_are_labels() {
        let mut picker = LabelPicker::new(vec![
            label("1", "work", Some("#ff0000")),
            label("2", "family", None),
        ]);
        assert_eq!(picker.chosen().as_deref(), Some(""), "all chats");
        picker.down();
        assert_eq!(picker.chosen().as_deref(), Some("1"));
        picker.down();
        assert_eq!(picker.chosen().as_deref(), Some("2"));
        picker.down();
        assert_eq!(picker.chosen().as_deref(), Some("2"), "there is no third row");
        picker.up();
        picker.up();
        picker.up();
        assert_eq!(picker.chosen().as_deref(), Some(""), "and it stops at the top");
    }

    #[test]
    fn reopening_on_a_filter_puts_the_cursor_on_it() {
        let mut picker = LabelPicker::new(vec![label("1", "work", None), label("2", "family", None)]);
        picker.select_filter(Some("2"));
        assert_eq!(picker.chosen().as_deref(), Some("2"));
        picker.select_filter(None);
        assert_eq!(picker.chosen().as_deref(), Some(""), "no filter is the first row");
        picker.select_filter(Some("gone"));
        assert_eq!(
            picker.chosen().as_deref(),
            Some(""),
            "a filter that no longer exists falls back to every chat"
        );
    }

    #[test]
    fn the_box_lists_every_chat_and_the_labels() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let picker = LabelPicker::new(vec![
            label("1", "work", Some("#ff0000")),
            label("2", "family", None),
        ]);
        let all = drawn(&picker, 60, 20, s);
        assert!(all.contains("labels"), "{all}");
        assert!(all.contains("all chats"), "{all}");
        assert!(all.contains("work"), "{all}");
        assert!(all.contains("family"), "{all}");
    }

    #[test]
    fn an_account_with_no_labels_says_so_instead_of_showing_only_all_chats() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let picker = LabelPicker::new(Vec::new());
        let all = drawn(&picker, 60, 20, s);
        assert!(all.contains("no labels on this account yet"), "{all}");
    }

    #[test]
    fn a_label_colour_is_read_or_ignored_not_guessed() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        assert_eq!(
            label_colour("#1f8f3a", s),
            ratatui::style::Color::Rgb(0x1f, 0x8f, 0x3a)
        );
        assert_eq!(label_colour("", s), s.dim.into());        assert_eq!(label_colour("#zzz", s), s.dim.into());        assert_eq!(label_colour("nonsense", s), s.dim.into());    }

    /// The chooser owns the keyboard while it is up, so it says what the keys do,
    /// and a full page of labels still shows them: the list used to draw twelve
    /// rows whatever the frame had room for.
    #[test]
    fn the_chooser_says_its_keys_and_keeps_them_on_a_full_page() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let labels: Vec<_> = (0..20)
            .map(|n| label(&format!("{n}"), &format!("label {n}"), None))
            .collect();
        let mut picker = LabelPicker::new(labels);
        // Twenty labels plus the "all chats" row: the last row is the twentieth
        // step down, and that is the one that has to stay on screen.
        for _ in 0..20 {
            picker.down();
        }
        let all = drawn(&picker, 64, 16, s);
        for row in all.lines() {
            println!("|{row}|");
        }
        assert!(all.contains("esc closes"), "{all}");
        assert!(all.contains("r rename"), "{all}");
        assert!(all.contains("label 19"), "the cursor is on screen: {all}");
    }

    #[test]
    fn a_failure_is_a_sentence_in_the_box() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut picker = LabelPicker::new(Vec::new());
        picker.error = Some("the store could not be read".into());
        assert!(drawn(&picker, 60, 20, s).contains("could not be read"));    }
}
