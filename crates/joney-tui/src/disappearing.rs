//! How long a chat's messages last. WhatsApp takes four answers and no others,
//! so this is a short list rather than a number to type: a timer this client
//! made up would be refused by the server and look like a failure.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette};

/// The four answers WhatsApp takes, in its own order: what it is called, and
/// the seconds the daemon is sent.
pub const CHOICES: [(&str, i64); 4] = [
    ("off", 0),
    ("24 hours", 86_400),
    ("7 days", 604_800),
    ("90 days", 7_776_000),
];

/// The chooser, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct DisappearingPicker {
    /// The chat whose timer this is.
    pub chat_jid: String,
    /// Its name, so the box says which chat it is about.
    pub chat_name: String,
    /// What the timer is now, when the chat says. `None` means this chat has
    /// not said, which is different from off.
    pub now: Option<i64>,
    /// Which row is chosen.
    pub selected: usize,
    /// Whether the chosen answer has been asked about and is waiting for a
    /// second press. A chat's timer is part of the account, so one key must not
    /// set it - and the cursor opens on "off" for a chat this device was not
    /// told about, which is the last answer that should go out on one press.
    pub asking: bool,
}

impl DisappearingPicker {
    pub fn new(chat_jid: String, chat_name: String, now: Option<i64>) -> DisappearingPicker {
        // The cursor starts on the timer the chat has now, so the first thing
        // the person sees is where they are.
        let selected = now
            .and_then(|secs| CHOICES.iter().position(|(_, value)| *value == secs))
            .unwrap_or(0);
        DisappearingPicker {
            chat_jid,
            chat_name,
            now,
            selected,
            asking: false,
        }
    }

    pub fn next(&mut self) {
        if self.selected + 1 < CHOICES.len() {
            self.selected += 1;
        }
        self.asking = false;
    }

    pub fn prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
        self.asking = false;
    }

    /// The row the cursor is on: what it is called, and the seconds to send.
    pub fn chosen(&self) -> (&'static str, i64) {
        CHOICES[self.selected.min(CHOICES.len() - 1)]
    }

    fn lines(&self) -> Vec<Line<'static>> {
        let mut out = vec![Line::from(Span::styled(
            format!(" {}", self.chat_name),
            Style::default()
                .fg(palette::TEXT)
                .add_modifier(Modifier::BOLD),
        ))];
        for (index, (label, secs)) in CHOICES.iter().enumerate() {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(palette::GROUND)
                    .bg(palette::ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette::TEXT)
            };
            let mut spans = vec![Span::styled(format!(" {label:<10}"), style)];
            if self.now == Some(*secs) {
                spans.push(Span::styled(
                    if chosen {
                        String::from(" now")
                    } else {
                        String::from(" now")
                    },
                    if chosen {
                        style
                    } else {
                        Style::default().fg(palette::DIM)
                    },
                ));
            }
            out.push(Line::from(spans));
        }
        if self.asking {
            out.push(Line::from(Span::styled(
                format!(" press enter again to set {}", self.chosen().0),
                Style::default().fg(palette::DANGER),
            )));
        }
        if self.now.is_none() {
            // whatsmeow reports a group's timer and nothing for a one-to-one
            // chat, so this is not "we have not asked": a linked device is not
            // told. Saying that is better than a blank that looks like off.
            out.push(Line::from(Span::styled(
                " a linked device is not told a 1:1 chat's timer",
                Style::default().fg(palette::FAINT),
            )));
        }
        out.push(Line::from(Span::styled(
            " ↑↓ choose · enter sets it · esc closes",
            Style::default().fg(palette::DIM),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 40.min(area.width);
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

        let block = overlay_block("disappearing messages");
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_starts_on_the_timer_the_chat_has_now() {
        let picker = DisappearingPicker::new(
            String::from("c@s.whatsapp.net"),
            String::from("Meera"),
            Some(604_800),
        );
        assert_eq!(picker.chosen(), ("7 days", 604_800));

        // A chat that has not said starts at off, which is the safe answer: the
        // first press cannot turn something on by accident.
        let unknown = DisappearingPicker::new(
            String::from("c@s.whatsapp.net"),
            String::from("Meera"),
            None,
        );
        assert_eq!(unknown.chosen(), ("off", 0));
    }

    #[test]
    fn the_rows_are_the_four_whatsapp_takes_and_nothing_else() {
        assert_eq!(
            CHOICES.iter().map(|(label, _)| *label).collect::<Vec<_>>(),
            vec!["off", "24 hours", "7 days", "90 days"]
        );
        let mut picker =
            DisappearingPicker::new(String::from("c@s.whatsapp.net"), String::from("Meera"), None);
        picker.next();
        assert_eq!(picker.chosen().1, 86_400);
        picker.next();
        picker.next();
        assert_eq!(picker.chosen().1, 7_776_000);
        picker.next();
        assert_eq!(picker.chosen().1, 7_776_000, "and the last row is the last");
    }
}
