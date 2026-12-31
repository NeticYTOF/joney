//!
//! Contact info (ui-spec 10.14): who this chat is with, and the keys that act on
//! a person rather than on a message.
//!
//! The card shows what the server sent and nothing it did not. `contact_info`
//! answers with a name and a number; the about text and whether the number is a
//! business account come from `business_profile`, which the card asks for at the
//! same time, so both are shown only when an answer arrived. Presence is not
//! asked for here - the thread's own header already carries it.

use joney_protocol::ContactCard as Wire;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::themes::Skin;
use crate::ui::{card, truncate};

/// The width 10.14 gives the info pane.
pub const WIDTH: u16 = 34;

/// The card, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct ContactInfo {
    pub jid: String,
    /// The name the chat list already has, shown at once while the server is
    /// asked, so the card is never blank.
    pub name: String,
    /// The number, once the server has sent one.
    pub phone: Option<String>,
    /// Whether the server has answered. Without this an empty number would read
    /// as "this person has none".
    pub answered: bool,
    pub error: Option<String>,
    /// Whether WhatsApp says this number is a business account.
    pub is_business: bool,
    /// The about text the business profile carried, when it carried one.
    pub about: Option<String>,
}

impl ContactInfo {
    pub fn loading(jid: String, name: String) -> ContactInfo {
        ContactInfo {
            jid,
            name,
            phone: None,
            answered: false,
            error: None,
            is_business: false,
            about: None,
        }
    }

    /// What `business_profile` answered. The card asked, so it may say: a
    /// business account, and the about text that comes with one.
    pub fn set_business(&mut self, is_business: bool, about: String) {
        self.is_business = is_business;
        let about = about.trim().to_string();
        if !about.is_empty() {
            self.about = Some(about);
        }
    }

    pub fn set_contact(&mut self, wire: Wire) {
        if !wire.name.trim().is_empty() {
            self.name = wire.name;
        }
        self.phone = wire.phone.filter(|number| !number.trim().is_empty());
        self.answered = true;
        self.error = None;
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
        self.answered = true;
    }

    /// The number as this card shows it: what the server sent, or the number out
    /// of the jid when it sent none, in the one shape every card prints.
    pub fn number(&self) -> String {
        let raw = self.phone.clone().unwrap_or_else(|| self.jid.clone());
        crate::ui::phone(&raw)
    }

    fn lines(&self, width: usize, s: &Skin) -> Vec<Line<'static>> {
        // the tile sits at the top left, so the words beside it start after it
        let lead = usize::from(crate::avatar::CELLS_ACROSS) + 1;
        let beside = width.saturating_sub(lead);
        let mut out = Vec::new();
        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {}", truncate(error, width)),
                Style::default().fg(s.bad.into()),
            )));
            return out;
        }
        out.push(Line::from(Span::styled(
            format!("{}{}", " ".repeat(lead), truncate(&self.name, beside)),
            Style::default()
                .fg(s.text.into())
                .add_modifier(Modifier::BOLD),
        )));
        out.push(Line::from(Span::styled(
            format!("{}{}", " ".repeat(lead), truncate(&self.number(), beside)),
            Style::default().fg(s.dim.into()),
        )));
        if !self.answered {
            out.push(Line::from(Span::styled(
                format!("{}asking the server…", " ".repeat(lead)),
                Style::default().fg(s.faint.into()),
            )));
        }
        if self.is_business {
            out.push(Line::from(Span::styled(
                format!("{}business account", " ".repeat(lead)),
                Style::default().fg(s.dim.into()),
            )));
        }
        if let Some(about) = &self.about {
            out.push(Line::from(Span::styled(
                format!("{}{}", " ".repeat(lead), truncate(about, beside)),
                Style::default().fg(s.dim.into()),
            )));
        }
        out.push(Line::from(Span::styled(
            format!(" {}", "─".repeat(width.saturating_sub(2))),
            Style::default().fg(s.faint.into()),
        )));
        // A call is not offered: the daemon refuses every call command with its
        // own reason, and a key that cannot do its job is not advertised.
        out.push(Line::from(Span::styled(
            " m message · b block",
            Style::default().fg(s.dim.into()),
        )));
        out.push(Line::from(Span::styled(
            " y copy · x clear · l labels",
            Style::default().fg(s.dim.into()),
        )));
        out.push(Line::from(Span::styled(
            " esc closes",
            Style::default().fg(s.dim.into()),
        )));
        out
    }

    pub fn draw(
        &self,
        buf: &mut Buffer,
        area: Rect,
        s: &Skin,
        avatar: Option<&crate::avatar::Avatar>,
    ) {
        let width = WIDTH.min(area.width);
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

        let inner = card(buf, rect, "contact", s);
        // the picture, or the letters when there is none: the card never has a
        // hole where a face would be
        let tile = Rect {
            x: inner.x,
            y: inner.y,
            width: crate::avatar::CELLS_ACROSS,
            height: crate::avatar::CELLS_DOWN,
        };
        crate::avatar::draw_tile(buf, tile, &self.name, avatar, s);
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

    #[test]
    fn the_card_shows_the_name_at_once_and_says_it_is_asking() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let card = ContactInfo::loading(String::from("919876543210@s.whatsapp.net"), String::from("Rachael"));
        let (w, h) = (40u16, 12u16);
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        card.draw(&mut buf, Rect::new(0, 0, w, h), s, None);
        let all = text(&buf, w, h);
        assert!(all.contains("Rachael"), "{all}");
        assert!(all.contains("asking the server"), "{all}");
        assert!(all.contains("m message"), "{all}");
    }

    #[test]
    fn a_business_account_and_its_about_are_drawn_because_the_card_asked() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = ContactInfo::loading(String::from("919876543210@s.whatsapp.net"), String::from("Rachael"));
        card.set_contact(Wire { name: String::from("Rachael"), phone: Some(String::from("+91 98765 43210")) });
        card.set_business(true, String::from("open 9 to 5, closed on Sunday"));
        let (w, h) = (48u16, 12u16);
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        card.draw(&mut buf, Rect::new(0, 0, w, h), s, None);
        let all = text(&buf, w, h);
        assert!(all.contains("business account"), "{all}");
        assert!(all.contains("open 9 to 5"), "{all}");
    }

    #[test]
    fn the_answer_replaces_the_number_and_stops_the_asking_line() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = ContactInfo::loading(String::from("919876543210@s.whatsapp.net"), String::from("919876543210"));
        card.set_contact(Wire { name: String::from("Rachael"), phone: Some(String::from("+91 98765 43210")) });
        let (w, h) = (40u16, 12u16);
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        card.draw(&mut buf, Rect::new(0, 0, w, h), s, None);
        let all = text(&buf, w, h);
        assert!(all.contains("Rachael"), "{all}");
        assert!(all.contains("+91 98765 43210"), "{all}");
        assert!(!all.contains("asking the server"), "{all}");
    }
}
