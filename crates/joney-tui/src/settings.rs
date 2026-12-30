//!
//! Settings (ui-spec 10.20): the account's own profile, its privacy rules as the
//! transport reports them, and the two things this client can change - the about
//! text and the account's name.
//!
//! The values are kept in WhatsApp's own words all the way to here, and this
//! screen is the only place they become English. That is deliberate: a mapping
//! done earlier would be a mapping done twice, and the second one is where a
//! wrong setting gets set.

use joney_protocol::{AccountProfile, PrivacySettings};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::themes::Skin;
use crate::ui::card;

/// The rules the card can change, in the order they are drawn: the field name
/// the daemon takes, and the label on screen. "about" is not here: it is the
/// profile text, not a privacy rule.
pub const CHANGES: [(&str, &str); 5] = [
    ("last_seen", "last seen"),
    ("profile_photo", "profile photo"),
    ("status", "status"),
    ("read_receipts", "read receipts"),
    ("group_add", "groups"),
];

/// The card, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub privacy: Option<PrivacySettings>,
    /// What this account says about itself. A separate answer from the privacy
    /// rules, so the card draws what has arrived and says the rest is coming.
    pub profile: Option<AccountProfile>,
    pub error: Option<String>,
    /// Which rule the arrows are on.
    pub selected: usize,
}

impl Settings {
    pub fn loading() -> Settings {
        Settings::default()
    }

    pub fn set_privacy(&mut self, privacy: PrivacySettings) {
        self.privacy = Some(privacy);
        self.error = None;
    }

    pub fn set_profile(&mut self, profile: AccountProfile) {
        self.profile = Some(profile);
        self.error = None;
    }

    /// The values a rule accepts, in the order enter cycles them.
    pub fn values(field: &str) -> &'static [&'static str] {
        match field {
            "read_receipts" => &["all", "none"],
            _ => &["all", "contacts", "contact_blacklist", "none"],
        }
    }

    /// What the rule is set to now, as the transport spells it.
    pub fn current(&self, field: &str) -> &str {
        let Some(privacy) = &self.privacy else {
            return "";
        };
        match field {
            "last_seen" => &privacy.last_seen,
            "profile_photo" => &privacy.profile_photo,
            "status" => &privacy.status,
            "read_receipts" => &privacy.read_receipts,
            "group_add" => &privacy.group_add,
            _ => "",
        }
    }

    pub fn down(&mut self) {
        if self.selected + 1 < CHANGES.len() {
            self.selected += 1;
        }
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// The change one press of enter would make: the next value in the rule's
    /// list, round to the first after the last. `None` when the card is
    /// read-only or has no settings yet, so a key can never claim a change the
    /// account cannot take.
    pub fn next_value(&self) -> Option<(&'static str, &'static str)> {
        if !self.privacy.as_ref()?.writable {
            return None;
        }
        let (field, _) = CHANGES.get(self.selected)?;
        let values = Self::values(field);
        let current = self.current(field);
        let index = values
            .iter()
            .position(|value| *value == current)
            .unwrap_or(values.len() - 1);
        Some((field, values[(index + 1) % values.len()]))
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

    fn lines(&self, width: usize, s: &Skin) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        // The account first: whose settings these are, and what this device is
        // linked as. A row whose answer has not arrived says so rather than
        // showing an empty name that looks like an account with no name.
        match &self.profile {
            Some(profile) => {
                let number = profile
                    .jid
                    .split('@')
                    .next()
                    .unwrap_or(&profile.jid)
                    .to_string();
                for (label, value) in [
                    ("number", number),
                    ("name", profile.push_name.clone()),
                    ("about", profile.about.clone()),
                    (
                        "devices",
                        match profile.devices {
                            0 => String::from("unknown"),
                            1 => String::from("1 linked"),
                            n => format!("{n} linked"),
                        },
                    ),
                ] {
                    // The value gets the room the label leaves, and a value
                    // that does not fit is cut with a mark: an about at its 139
                    // character limit ran off the box and stopped mid-word with
                    // nothing to say it had been cut, so it read as the whole
                    // thing.
                    out.push(Line::from(vec![
                        Span::styled(
                            format!(" {label:<14}"),
                            Style::default().fg(s.dim.into()),
                        ),
                        Span::styled(
                            crate::ui::truncate(&value, width.saturating_sub(15)),
                            Style::default().fg(s.text.into()),
                        ),
                    ]));
                }
            }
            None if self.error.is_none() => {
                out.push(Line::from(Span::styled(
                    " asking the server who this account is\u{2026}",
                    Style::default().fg(s.faint.into()),
                )));
            }
            None => {}
        }
        if self.profile.is_some() {
            out.push(Line::from(Span::styled(
                "\u{2500}".repeat(width),
                Style::default().fg(s.line.into()),
            )));
        }
        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {error}"),
                Style::default().fg(s.bad.into()),
            )));
            return out;
        }
        let Some(privacy) = &self.privacy else {
            out.push(Line::from(Span::styled(
                " asking the server…",
                Style::default().fg(s.faint.into()),
            )));
            return out;
        };

        for (index, (field, label)) in CHANGES.iter().enumerate() {
            let chosen = index == self.selected && privacy.writable;
            let (label_style, value_style) = if chosen {
                (
                    Style::default()
                        .fg(s.paper.into())
                        .bg(s.accent.into())
                        .add_modifier(Modifier::BOLD),
                    Style::default().fg(s.paper.into()).bg(s.accent.into()),
                )
            } else {
                (
                    Style::default().fg(s.dim.into()),
                    Style::default().fg(s.text.into()),
                )
            };
            let value = Self::word(self.current(field)).to_string();
            out.push(Line::from(vec![
                Span::styled(format!(" {label:<14}"), label_style),
                Span::styled(crate::ui::truncate(&value, width.saturating_sub(15)), value_style),
            ]));
        }
        // The profile text is shown above, from the profile answer. The privacy
        // answer carries no about text of its own, so drawing one here would be
        // a row that always says "unknown".

        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(s.line.into()),
        )));
        out.push(Line::from(Span::styled(
            if privacy.writable {
                " ↑↓ choose · enter change".to_string()
            } else {
                " read-only: change in WhatsApp".to_string()
            },
            Style::default().fg(s.faint.into()),
        )));
        out.push(Line::from(Span::styled(
            " n name · a about · esc close".to_string(),
            Style::default().fg(s.faint.into()),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin) {
        let width = 52.min(area.width);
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

        let inner = card(buf, rect, "settings", s);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    fn writable() -> PrivacySettings {
        PrivacySettings {
            last_seen: "contacts".into(),
            profile_photo: "all".into(),
            about: String::new(),
            status: "contacts".into(),
            read_receipts: "all".into(),
            group_add: "contact_blacklist".into(),
            writable: true,
        }
    }

    fn text_of(lines: &[ratatui::text::Line<'static>], s: &Skin) -> String {
        lines
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.clone()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A value that does not fit its row is cut with a mark. An about at its
    /// 139 character limit ran off the box and stopped mid-word, which read as
    /// the whole thing.
    #[test]
    fn a_long_value_is_cut_with_a_mark_rather_than_stopping_mid_word() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Settings::loading();
        card.set_profile(joney_protocol::AccountProfile {
            jid: String::from("919800000001@s.whatsapp.net"),
            push_name: String::from("Aarav"),
            about: "a".repeat(139),
            devices: 2,
        });
        let drawn = text_of(&card.lines(50, s), s);
        assert!(drawn.contains('…'), "the cut is marked: {drawn}");
    }

    #[test]
    fn the_card_names_the_account_and_says_when_it_is_still_asking() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Settings::loading();
        let before = text_of(&card.lines(50, s), s);
        assert!(
            before.contains("who this account is"),
            "before the answer the card says it is asking: {before}"
        );

        card.set_profile(joney_protocol::AccountProfile {
            jid: String::from("919800000001@s.whatsapp.net"),
            push_name: String::from("Aarav"),
            about: String::from("on the terminal"),
            devices: 2,
        });
        let after = text_of(&card.lines(50, s), s);
        assert!(after.contains("919800000001"), "the number: {after}");
        assert!(after.contains("Aarav"), "the name: {after}");
        assert!(after.contains("on the terminal"), "the about text: {after}");
        assert!(after.contains("2 linked"), "the device count: {after}");
        assert!(
            !after.contains("who this account is"),
            "and it stops asking once the answer is in: {after}"
        );
    }

    #[test]
    fn enter_offers_the_next_value_a_rule_accepts() {
        let mut card = Settings::loading();
        card.set_privacy(writable());
        assert_eq!(
            card.next_value(),
            Some(("last_seen", "contact_blacklist")),
            "after contacts comes the blacklist"
        );
        card.down();
        assert_eq!(card.next_value(), Some(("profile_photo", "contacts")));
        card.down();
        card.down();
        assert_eq!(
            card.next_value(),
            Some(("read_receipts", "none")),
            "read receipts only have two values"
        );
        card.down();
        assert_eq!(
            card.next_value(),
            Some(("group_add", "none")),
            "and the last value wraps to the first"
        );
    }

    /// The footer a writable card draws names the key that changes a rule. The
    /// read-only footer is tested beside this one and the daemon says the sidecar
    /// answers writable; this is the half that proves the card says so on screen,
    /// which is what was broken: the answer said it could not write, so the card
    /// offered nothing and told the person to use WhatsApp.
    #[test]
    fn a_writable_card_says_which_key_changes_a_rule() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Settings::loading();
        card.set_privacy(writable());
        let drawn = text_of(&card.lines(50, s), s);
        assert!(drawn.contains("enter change"), "{drawn}");
        assert!(!drawn.contains("read-only"), "{drawn}");
    }

    #[test]
    fn a_read_only_card_offers_no_change() {
        let mut card = Settings::loading();
        let mut privacy = writable();
        privacy.writable = false;
        card.set_privacy(privacy);
        assert_eq!(card.next_value(), None, "a key must not claim a change");
    }

    #[test]
    fn the_card_marks_the_rule_the_arrows_are_on() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Settings::loading();
        card.set_privacy(writable());
        card.down();
        let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 60, 20));
        card.draw(&mut buf, ratatui::layout::Rect::new(0, 0, 60, 20), s);
        let accent = (0..20u16)
            .flat_map(|y| (0..60u16).map(move |x| (x, y)))
            .any(|(x, y)| buf[(x, y)].bg == s.accent.into());
        assert!(accent, "the chosen rule is filled with the accent colour");
    }

    use super::*;

    fn drawn(card: &Settings, width: u16, height: u16, s: &Skin) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        card.draw(&mut buf, Rect::new(0, 0, width, height), s);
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
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Settings::loading();
        card.set_privacy(privacy(false));
        let all = drawn(&card, 60, 20, s);
        assert!(all.contains("settings"), "{all}");
        assert!(all.contains("last seen"), "{all}");
        assert!(all.contains("my contacts"), "{all}");
        assert!(all.contains("everyone"), "{all}");
        assert!(all.contains("read receipts"), "{all}");
        assert!(all.contains("read-only"), "and says it cannot be changed: {all}");
    }

    #[test]
    fn a_card_that_has_not_answered_says_it_is_asking() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let card = Settings::loading();
        assert!(drawn(&card, 60, 20, s).contains("asking the server"));    }

    #[test]
    fn a_failure_is_a_sentence() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Settings::loading();
        card.set_error("this store is not paired".into());
        assert!(drawn(&card, 60, 20, s).contains("not paired"));    }
}
