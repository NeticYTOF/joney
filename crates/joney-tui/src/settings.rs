//!
//! Settings (ui-spec 10.20), read-only for now: the account's privacy, as the
//! transport reports it.
//!
//! The values are kept in WhatsApp's own words all the way to here, and this
//! screen is the only place they become English. That is deliberate: a mapping
//! done earlier would be a mapping done twice, and the second one is where a
//! wrong setting gets set.

use joney_protocol::PrivacySettings;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette};

/// The card, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub privacy: Option<PrivacySettings>,
    pub error: Option<String>,
}

impl Settings {
    pub fn loading() -> Settings {
        Settings::default()
    }

    pub fn set_privacy(&mut self, privacy: PrivacySettings) {
        self.privacy = Some(privacy);
        self.error = None;
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }

    /// What a transport value means to a person. A value this build does not
    /// know is shown as it arrived rather than guessed at: "contact_blacklist"
    /// on screen is odd but true, and "everyone" would be neither.
    pub fn word(value: &str) -> &str {
        match value {
            "all" => "everyone",
            "contacts" => "my contacts",
            "contact_blacklist" => "my contacts except…",
            "contact_allowlist" => "only some contacts",
            "none" => "nobody",
            "match_last_seen" => "same as last seen",
            "known" => "people I know",
            "on_standard" => "on",
            "off" => "off",
            "" => "unknown",
            other => other,
        }
    }

    fn lines(&self, width: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {error}"),
                Style::default().fg(palette::DANGER),
            )));
            return out;
        }
        let Some(privacy) = &self.privacy else {
            out.push(Line::from(Span::styled(
                " asking the server…",
                Style::default().fg(palette::FAINT),
            )));
            return out;
        };

        let rows = [
            ("last seen", privacy.last_seen.as_str()),
            ("profile photo", privacy.profile_photo.as_str()),
            ("about", privacy.about.as_str()),
            ("status", privacy.status.as_str()),
            ("read receipts", privacy.read_receipts.as_str()),
            ("groups", privacy.group_add.as_str()),
        ];
        for (label, value) in rows {
            out.push(Line::from(vec![
                Span::styled(
                    format!(" {label:<14}"),
                    Style::default().fg(palette::DIM),
                ),
                Span::styled(
                    Self::word(value).to_string(),
                    Style::default().fg(palette::TEXT),
                ),
            ]));
        }

        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(palette::LINE),
        )));
        out.push(Line::from(Span::styled(
            if privacy.writable {
                " changing these is not built yet".to_string()
            } else {
                " read-only: this account's settings are changed in WhatsApp".to_string()
            },
            Style::default().fg(palette::FAINT),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 52.min(area.width);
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

        let block = overlay_block("settings");
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(card: &Settings, width: u16, height: u16) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        card.draw(&mut buf, Rect::new(0, 0, width, height));
        let mut out = String::new();
        for y in 0..height {
            for x in 0..width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn privacy(writable: bool) -> PrivacySettings {
        PrivacySettings {
            last_seen: "contacts".into(),
            profile_photo: "all".into(),
            about: "contact_blacklist".into(),
            status: "contacts".into(),
            read_receipts: "all".into(),
            group_add: "contact_blacklist".into(),
            writable,
        }
    }

    #[test]
    fn every_value_a_person_reads_is_english() {
        assert_eq!(Settings::word("all"), "everyone");
        assert_eq!(Settings::word("contacts"), "my contacts");
        assert_eq!(Settings::word("contact_blacklist"), "my contacts except…");
        assert_eq!(Settings::word("none"), "nobody");
        assert_eq!(Settings::word("match_last_seen"), "same as last seen");
        assert_eq!(Settings::word(""), "unknown");
    }

    #[test]
    fn a_value_this_build_does_not_know_is_shown_as_it_arrived() {
        assert_eq!(
            Settings::word("something_new"),
            "something_new",
            "odd but true beats a guess"
        );
    }

    #[test]
    fn the_card_lists_every_setting_in_words() {
        let mut card = Settings::loading();
        card.set_privacy(privacy(false));
        let all = drawn(&card, 60, 20);
        assert!(all.contains("settings"), "{all}");
        assert!(all.contains("last seen"), "{all}");
        assert!(all.contains("my contacts"), "{all}");
        assert!(all.contains("everyone"), "{all}");
        assert!(all.contains("read receipts"), "{all}");
        assert!(all.contains("read-only"), "and says it cannot be changed: {all}");
    }

    #[test]
    fn a_card_that_has_not_answered_says_it_is_asking() {
        let card = Settings::loading();
        assert!(drawn(&card, 60, 20).contains("asking the server"));
    }

    #[test]
    fn a_failure_is_a_sentence() {
        let mut card = Settings::loading();
        card.set_error("this store is not paired".into());
        assert!(drawn(&card, 60, 20).contains("not paired"));
    }
}
