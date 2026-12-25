//! The channel card: what a channel says about itself.
//!
//! A channel is one voice to many readers, so the card shows the things a
//! person checks before reading or following one: the name, what it is for, how
//! many people follow it, whether WhatsApp verified it, and the invite code
//! when the server gives one. Read-only: following, muting and creating are
//! separate actions and none of them are built yet.

use joney_protocol::ChannelInfo;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::overlay::wrap;
use crate::ui::{overlay_block, palette, truncate};

/// The card, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct ChannelCard {
    pub id: String,
    /// What the channel said about itself, once it has answered.
    pub info: Option<ChannelInfo>,
    /// Why it did not answer, when it did not.
    pub error: Option<String>,
}

impl ChannelCard {
    pub fn loading(id: String) -> ChannelCard {
        ChannelCard {
            id,
            ..Default::default()
        }
    }

    pub fn set_info(&mut self, info: ChannelInfo) {
        self.info = Some(info);
        self.error = None;
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
        self.info = None;
    }

    /// How many people follow it. A count the server did not send is not zero
    /// followers: it is a number nobody has, and saying "0" would be a claim.
    pub fn followers(count: u64) -> String {
        match count {
            0 => "the server gave no follower count".to_string(),
            1 => "1 follower".to_string(),
            n => format!("{n} followers"),
        }
    }

    /// The line under the title: followers, and the check mark when it has one.
    pub fn summary(&self) -> String {
        match &self.info {
            Some(info) => {
                let mut line = Self::followers(info.subscribers);
                if info.verified {
                    line.push_str(", verified by WhatsApp");
                }
                line
            }
            None => match &self.error {
                Some(_) => "couldn't read this channel".to_string(),
                None => "asking the server…".to_string(),
            },
        }
    }

    fn lines(&self, width: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            format!(" {}", truncate(&self.summary(), width)),
            Style::default().fg(palette::DIM),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(palette::LINE),
        )));

        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {error}"),
                Style::default().fg(palette::DANGER),
            )));
            return out;
        }
        let Some(info) = &self.info else {
            out.push(Line::from(Span::styled(
                " asking the server…",
                Style::default().fg(palette::FAINT),
            )));
            return out;
        };

        let description = info.description.trim();
        if description.is_empty() {
            out.push(Line::from(Span::styled(
                " this channel does not describe itself",
                Style::default().fg(palette::FAINT),
            )));
        } else {
            for line in wrap(description, width.saturating_sub(1)) {
                out.push(Line::from(Span::styled(
                    format!(" {line}"),
                    Style::default().fg(palette::TEXT),
                )));
            }
        }

        match info.invite.as_deref().filter(|code| !code.trim().is_empty()) {
            Some(code) => out.push(Line::from(Span::styled(
                format!(" invite {}", truncate(code, width.saturating_sub(9))),
                Style::default().fg(palette::FAINT),
            ))),
            // The server gives an invite code only when the channel has a link.
            // Saying nothing is better than showing an empty one.
            None => {}
        }
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 56.min(area.width);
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

        let title = self
            .info
            .as_ref()
            .map(|info| info.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| self.id.clone());
        let block = overlay_block(&title);
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> ChannelInfo {
        ChannelInfo {
            id: "1203630@newsletter".into(),
            name: "Aarav's channel".into(),
            description: "notes on what I am building".into(),
            subscribers: 4200,
            verified: true,
            invite: Some("AABBCC".into()),
        }
    }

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
    fn a_card_that_has_not_answered_says_it_is_asking() {
        let card = ChannelCard::loading("1203630@newsletter".into());
        assert_eq!(card.summary(), "asking the server…");
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20));
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("1203630@newsletter"), "the id is the title: {drawn}");
        assert!(drawn.contains("asking the server"), "{drawn}");
    }

    #[test]
    fn an_answered_card_names_the_channel_and_its_followers() {
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        card.set_info(info());
        assert_eq!(card.summary(), "4200 followers, verified by WhatsApp");
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20));
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("Aarav's channel"), "the title: {drawn}");
        assert!(drawn.contains("4200 followers"), "{drawn}");
        assert!(drawn.contains("verified by WhatsApp"), "{drawn}");
        assert!(drawn.contains("notes on what I am building"), "{drawn}");
        assert!(drawn.contains("invite AABBCC"), "{drawn}");
        // The grid is the render: a failure here shows what was on screen.
        println!("{drawn}");
    }

    #[test]
    fn a_channel_nobody_follows_yet_is_not_a_missing_count() {
        assert_eq!(ChannelCard::followers(1), "1 follower");
        assert_eq!(
            ChannelCard::followers(0),
            "the server gave no follower count",
            "zero is a number the server did not send, not a real count"
        );
    }

    #[test]
    fn a_failure_is_a_sentence_not_an_empty_channel() {
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        card.set_error("that jid is not a channel".into());
        assert_eq!(card.summary(), "couldn't read this channel");
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20));
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("that jid is not a channel"), "{drawn}");
        assert!(!drawn.contains("followers"), "no count is invented: {drawn}");
    }

    #[test]
    fn a_channel_that_describes_nothing_says_so() {
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        let mut bare = info();
        bare.description = "   ".into();
        bare.invite = None;
        bare.verified = false;
        bare.subscribers = 1;
        card.set_info(bare);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20));
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("does not describe itself"), "{drawn}");
        assert!(!drawn.contains("invite"), "no invite is drawn: {drawn}");
        assert_eq!(card.summary(), "1 follower");
    }
}
