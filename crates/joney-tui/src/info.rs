//!
//! Message info (ui-spec 10.12): what happened to one message after it was sent.
//!
//! The overlay answers questions a person actually asks: did it arrive, was it
//! read, is it starred, and what did it say before it was edited. It never
//! invents a state it does not have: an ack the store has not seen is shown as
//! unknown, not as delivered.

use joney_protocol::{Ack, MessageInfo};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::themes::Skin;
use crate::ui::{card, truncate};

/// How many edits are on screen at once.
pub const VISIBLE_EDITS: usize = 6;

/// The overlay, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct InfoCard {
    /// The chat the message is in. The card is a snapshot of one message, and
    /// asking again when that message changes needs both halves of its address.
    pub chat_jid: String,
    pub message_id: String,
    pub info: Option<MessageInfo>,
    pub error: Option<String>,
}

impl InfoCard {
    pub fn loading(chat_jid: String, message_id: String) -> InfoCard {
        InfoCard {
            chat_jid,
            message_id,
            ..Default::default()
        }
    }

    pub fn set_info(&mut self, info: MessageInfo) {
        self.info = Some(info);
        self.error = None;
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
        self.info = None;
    }

    /// What an ack means in words. `Unknown` is its own answer: the store has
    /// not been told, which is not the same as not delivered.
    pub fn ack_words(ack: Ack) -> &'static str {
        match ack {
            Ack::Pending => "sending",
            Ack::Sent => "sent, not delivered",
            Ack::Delivered => "delivered",
            Ack::Read => "read",
            Ack::Played => "played",
Ack::Failed => "not sent",
        }
    }

    /// The line at the top: a message this account sent reports its receipt; one
    /// that arrived has no receipt to report, so it says it was received rather
    /// than borrowing a state that means nothing for it.
    pub fn receipt(info: &MessageInfo) -> &'static str {
        if info.message.from_me {
            Self::ack_words(info.ack)
        } else {
            "received"
        }
    }

    fn lines(&self, width: usize, rows: usize, s: &Skin) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        let Some(info) = &self.info else {
            out.push(Line::from(Span::styled(
                match &self.error {
                    Some(error) => format!(" {error}"),
                    None => " asking the store…".to_string(),
                },
                Style::default().fg(if self.error.is_some() {
                    s.bad.into()
                } else {
                    s.faint.into()
                }),
            )));
            return out;
        };

        // Who sent it and when. The card is about one message, and one that
        // says how far that message got without saying whose it is or when it
        // went leaves the reader to guess which message they opened.
        let when = crate::app::message_time(info.message.ts);
        let who = if info.message.from_me {
            String::from("you")
        } else if !info.message.sender_name.trim().is_empty() {
            info.message.sender_name.clone()
        } else {
            // A person this device has no name for is named by their number,
            // never by the wire address.
            crate::ui::bare_jid(&info.message.sender_jid)
        };
        let room = width
            .saturating_sub(1 + when.chars().count() + 2)
            .max(6);
        out.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                truncate(&who, room),
                Style::default()
                    .fg(s.text.into())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(when, Style::default().fg(s.dim.into())),
        ]));

        out.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                Self::receipt(info),
                Style::default()
                    .fg(match info.ack {
                        Ack::Read | Ack::Played => s.good.into(),
Ack::Failed => s.warn.into(),
                        Ack::Pending => s.warn.into(),
                        _ => s.text.into(),
                    })
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        out.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                if info.starred { "starred" } else { "not starred" },
                Style::default().fg(s.dim.into()),
            ),
            Span::raw("  "),
            Span::styled(
                match info.edited_at {
                    Some(_) => "edited",
                    None => "not edited",
                },
                Style::default().fg(s.dim.into()),
            ),
        ]));

        let text = info.message.text.clone().unwrap_or_else(|| "[no text]".into());
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(s.line.into()),
        )));
        out.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                truncate(&text, width.saturating_sub(1)),
                Style::default().fg(s.text.into()),
            ),
        ]));

        if info.edits.is_empty() {
            return out;
        }
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(s.line.into()),
        )));
        out.push(Line::from(Span::styled(
            format!(
                " {}",
                crate::ui::counted(info.edits.len(), "earlier version", "earlier versions")
            ),
            Style::default().fg(s.dim.into()),
        )));
        // The card owns the keyboard while it is up, so it says how to leave it,
        // and the versions it lists are what the frame has left after that line:
        // a card that drew six versions and pushed "esc closes" off the bottom
        // was a card that hid its only way out.
        let fixed = 8 + usize::from(info.edits.len() > VISIBLE_EDITS);
        let shown = VISIBLE_EDITS.min(rows.saturating_sub(fixed)).max(1);
        for edit in info.edits.iter().take(shown) {
            out.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    truncate(&edit.old_text, width.saturating_sub(1)),
                    Style::default().fg(s.faint.into()),
                ),
            ]));
        }
        // The line above counts every earlier version, so a card that drew six
        // and said nothing about the rest would leave a person believing they
        // had seen them all. There is no key to page through them here, so the
        // card says how many it is not showing.
        let hidden = info.edits.len().saturating_sub(shown);
        if hidden > 0 {
            out.push(Line::from(Span::styled(
                format!(
                    " and {}",
                    crate::ui::counted(hidden, "older version", "older versions")
                ),
                Style::default().fg(s.dim.into()),
            )));
        }
        out.push(Line::from(Span::styled(
            " esc closes",
            Style::default().fg(s.dim.into()),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin) {
        let width = 60.min(area.width);
        let rows = area.height.saturating_sub(2) as usize;
        let lines = self.lines(width.saturating_sub(2) as usize, rows, s);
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

        let inner = card(buf, rect, "message info", s);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use joney_protocol::{EditEntry, Message};

    fn message() -> Message {
        let mut message = Message::new("m1", "c@s.whatsapp.net", 10);
        message.text = Some("the invoice is late".into());
        // The card is mostly about receipts, and only a message this account
        // sent has one.
        message.from_me = true;
        message
    }

    fn info(ack: Ack, starred: bool, edits: Vec<EditEntry>) -> MessageInfo {
        MessageInfo {
            message: message(),
            ack,
            starred,
            edited_at: edits.first().map(|edit| edit.at),
            edits,
        }
    }

    fn text_of(card: &InfoCard, width: u16, height: u16, s: &Skin) -> String {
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

    #[test]
    fn every_receipt_has_words_and_an_incoming_message_has_its_own() {
        assert_eq!(InfoCard::ack_words(Ack::Read), "read");
        assert_eq!(InfoCard::ack_words(Ack::Failed), "not sent");
        assert_eq!(InfoCard::ack_words(Ack::Delivered), "delivered");
        assert_eq!(
            InfoCard::ack_words(Ack::Sent),
            "sent, not delivered",
            "sent is not delivered"
        );
        let mut incoming = info(Ack::Sent, false, Vec::new());
        incoming.message.from_me = false;
        assert_eq!(
            InfoCard::receipt(&incoming),
            "received",
            "an incoming message borrows no receipt"
        );
        let mut outgoing = info(Ack::Delivered, false, Vec::new());
        outgoing.message.from_me = true;
        assert_eq!(InfoCard::receipt(&outgoing), "delivered");
    }

    /// The card owns the keyboard while it is up, so it says how to leave it, and
    /// a message with more versions than the frame has room for still shows that
    /// line. It used to draw six versions and push the only way out off the
    /// bottom of a 64x16 frame.
    #[test]
    fn a_card_full_of_versions_still_says_how_to_close_it() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let edits: Vec<EditEntry> = (0..10)
            .map(|n| EditEntry {
                old_text: format!("version {n}"),
                at: 10 + n,
            })
            .collect();
        let mut card = InfoCard::loading("c@s.whatsapp.net".into(), "m1".into());
        card.set_info(info(Ack::Delivered, false, edits));
        let drawn = text_of(&card, 64, 16, s);
        for row in drawn.lines() {
            println!("|{row}|");
        }
        assert!(drawn.contains("esc closes"), "the way out: {drawn}");
        assert!(
            drawn.contains("older version"),
            "and the count of what it cannot show: {drawn}"
        );
    }

    #[test]
    fn a_card_that_has_not_answered_says_it_is_asking() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let card = InfoCard::loading("c@s.whatsapp.net".into(), "m1".into());
        assert!(text_of(&card, 70, 20, s).contains("asking the store"));    }

    #[test]
    fn the_card_says_the_receipt_the_star_and_the_text() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = InfoCard::loading("c@s.whatsapp.net".into(), "m1".into());
        card.set_info(info(Ack::Read, true, Vec::new()));
        let drawn = text_of(&card, 70, 20, s);
        assert!(drawn.contains("read"), "{drawn}");
        assert!(drawn.contains("starred"), "{drawn}");
        assert!(drawn.contains("not edited"), "{drawn}");
        assert!(drawn.contains("the invoice is late"), "{drawn}");
        assert!(!drawn.contains("earlier version"), "{drawn}");
    }

    #[test]
    fn an_edited_message_shows_how_many_versions_and_what_they_said() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = InfoCard::loading("c@s.whatsapp.net".into(), "m1".into());
        card.set_info(info(
            Ack::Delivered,
            false,
            vec![
                EditEntry {
                    old_text: "the invoice is early".into(),
                    at: 11,
                },
                EditEntry {
                    old_text: "the invoice".into(),
                    at: 12,
                },
            ],
        ));
        let drawn = text_of(&card, 70, 20, s);
        assert!(drawn.contains("2 earlier version"), "{drawn}");
        assert!(drawn.contains("the invoice is early"), "{drawn}");
        assert!(drawn.contains("edited"), "{drawn}");
        assert!(drawn.contains("not starred"), "{drawn}");
    }

    /// The line above the versions counts all of them. Only six are drawn, so
    /// when there are more the card says how many it is not showing rather than
    /// letting the count stand over a list that does not add up.
    #[test]
    fn more_versions_than_fit_are_counted_out_loud() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let edits: Vec<EditEntry> = (0..8)
            .map(|n| EditEntry {
                old_text: format!("version {n}"),
                at: 10 + n,
            })
            .collect();
        let mut card = InfoCard::loading("c@s.whatsapp.net".into(), "m1".into());
        card.set_info(info(Ack::Delivered, false, edits));
        let drawn = text_of(&card, 70, 24, s);
        assert!(drawn.contains("8 earlier version"), "{drawn}");
        assert!(
            drawn.contains("and 2 older versions"),
            "the two it cannot show are named: {drawn}"
        );
    }

    #[test]
    fn a_failure_is_a_sentence() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = InfoCard::loading("c@s.whatsapp.net".into(), "m1".into());
        card.set_error("no such message".into());
        assert!(text_of(&card, 70, 20, s).contains("no such message"));    }

    /// The card is titled "message info", so it says whose message it is and
    /// when it was sent. Without that the reader has to guess which message they
    /// opened from the words alone.
    #[test]
    fn the_card_says_who_sent_it_and_when() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut arriving = info(Ack::Sent, false, Vec::new());
        arriving.message.from_me = false;
        arriving.message.sender_name = String::from("Meera");
        let mut card = InfoCard::loading("c@s.whatsapp.net".into(), "m1".into());
        card.set_info(arriving);
        let drawn = text_of(&card, 70, 20, s);
        assert!(drawn.contains("Meera"), "{drawn}");
        assert!(
            drawn.contains(&crate::app::message_time(10)),
            "the time it was sent: {drawn}"
        );
    }

    /// A message this account sent is not named after the account: the card says
    /// "you", which is what the person reading it is.
    #[test]
    fn an_own_message_is_named_you() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = InfoCard::loading("c@s.whatsapp.net".into(), "m1".into());
        let mut own = info(Ack::Read, false, Vec::new());
        own.message.from_me = true;
        own.message.sender_name = String::from("Aarav Singh");
        card.set_info(own);
        let drawn = text_of(&card, 70, 20, s);
        assert!(drawn.contains("you"), "{drawn}");
        assert!(
            !drawn.contains("Aarav Singh"),
            "the card does not name the account holder: {drawn}"
        );
    }

    /// A sender this device has no name for is named by their number. The wire
    /// address is not something a person reads on screen.
    #[test]
    fn a_sender_with_no_name_is_named_by_their_number() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut arriving = info(Ack::Sent, false, Vec::new());
        arriving.message.from_me = false;
        arriving.message.sender_name = String::new();
        arriving.message.sender_jid = String::from("919988776655@s.whatsapp.net");
        let mut card = InfoCard::loading("c@s.whatsapp.net".into(), "m1".into());
        card.set_info(arriving);
        let drawn = text_of(&card, 70, 20, s);
        assert!(drawn.contains("+919988776655"), "{drawn}");
        assert!(!drawn.contains("@s.whatsapp.net"), "{drawn}");
    }
}
