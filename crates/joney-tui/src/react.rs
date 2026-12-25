//!
//! One emoji on a message, which is the whole of what a reaction is. Six are
//! offered because those are the six WhatsApp puts first, and the way off is a
//! row of its own rather than a second press on the same emoji: a person
//! removing a reaction should not have to remember which one they picked.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette};

/// The six WhatsApp offers first, in its own order.
pub const QUICK: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

/// The row that takes this account's reaction off.
pub const REMOVE: &str = "remove my reaction";

/// The picker, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct ReactPicker {
    /// The message the emoji goes on.
    pub message_id: String,
    /// Which row is chosen.
    pub selected: usize,
}

impl ReactPicker {
    pub fn new(message_id: String) -> ReactPicker {
        ReactPicker {
            message_id,
            selected: 0,
        }
    }

    /// Every row: the six quick ones, then the way off.
    pub fn rows() -> Vec<&'static str> {
        let mut rows: Vec<&'static str> = QUICK.to_vec();
        rows.push(REMOVE);
        rows
    }

    pub fn next(&mut self) {
        if self.selected + 1 < Self::rows().len() {
            self.selected += 1;
        }
    }

    pub fn prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// The row the cursor is on.
    pub fn chosen(&self) -> &'static str {
        let rows = Self::rows();
        rows[self.selected.min(rows.len() - 1)]
    }

    /// Whether the chosen row takes a reaction off rather than putting one on.
    pub fn chosen_removes(&self) -> bool {
        self.chosen() == REMOVE
    }

    fn lines(&self) -> Vec<Line<'static>> {
        let mut row = vec![Span::styled(" ", Style::default())];
        for (index, emoji) in Self::rows().iter().enumerate() {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(palette::GROUND)
                    .bg(palette::ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette::TEXT)
            };
            // The label under each emoji is its number, so a press of that
            // number picks it without moving the cursor first.
            let label = if index < QUICK.len() {
                format!(" {} ", index + 1)
            } else {
                String::from(" off ")
            };
            row.push(Span::styled(label, style));
            row.push(Span::styled(format!("{emoji} "), style));
        }
        vec![
            Line::from(row),
            Line::from(Span::styled(
                " ← → pick · 1-6 quick · enter sends · esc closes",
                Style::default().fg(palette::DIM),
            )),
        ]
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 44.min(area.width);
        let lines = self.lines();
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

        let block = overlay_block("react");
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(picker: &ReactPicker, width: u16, height: u16) -> String {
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
    fn the_picker_offers_the_six_and_the_way_off() {
        let picker = ReactPicker::new("m1".into());
        let drawn = drawn(&picker, 60, 12);
        for emoji in QUICK {
            assert!(drawn.contains(emoji), "{emoji} is missing: {drawn}");
        }
        assert!(drawn.contains("off"), "the way off is a row: {drawn}");
        assert!(drawn.contains("enter sends"), "{drawn}");
    }

    #[test]
    fn the_cursor_moves_over_seven_rows_and_stops_at_the_ends() {
        let mut picker = ReactPicker::new("m1".into());
        assert_eq!(picker.chosen(), QUICK[0]);
        picker.prev();
        assert_eq!(picker.chosen(), QUICK[0], "nothing before the first");
        for _ in 0..10 {
            picker.next();
        }
        assert_eq!(picker.chosen(), REMOVE, "the last row is the way off");
        assert!(picker.chosen_removes());
        assert_eq!(ReactPicker::rows().len(), 7);
    }
}
