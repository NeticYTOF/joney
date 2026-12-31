//! Accounts (ui-spec 10.3): the accounts joney holds, not the devices linked to
//! the phone. Two of the spec's keys have a command behind them - reconnect and
//! log out - and this screen offers those two. Switching, adding and removing an
//! account have no command in the protocol, so no key here claims to do them.

use joney_protocol::{Account, AccountState};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::themes::Skin;
use crate::tile::centred;
use crate::ui::{card, truncate};

/// The width 10.3 gives the list.
pub const WIDTH: u16 = 60;

/// The card, as the screen holds it. The accounts themselves live on the app,
/// which is what the daemon's list already fills.
#[derive(Debug, Clone, Default)]
pub struct Accounts {
    pub at: usize,
    /// The account a question is being asked about: its device id, and whether
    /// the question is logging it out rather than reconnecting it.
    pub asking: Option<(String, bool)>,
}

impl Accounts {
    pub fn up(&mut self) {
        self.at = self.at.saturating_sub(1);
    }

    pub fn down(&mut self, count: usize) {
        if self.at + 1 < count {
            self.at += 1;
        }
    }

    /// The account under the cursor, out of the app's list.
    pub fn chosen<'a>(&self, accounts: &'a [Account]) -> Option<&'a Account> {
        accounts.get(self.at)
    }

    /// Reconnecting changes nothing that cannot be undone, so it needs no second
    /// press; logging out ends a session, so it asks twice.
    pub fn ask_logout(&mut self, accounts: &[Account]) -> Option<String> {
        let device = self.chosen(accounts)?.device_id.clone();
        match &self.asking {
            Some((asked, true)) if asked == &device => {
                self.asking = None;
                Some(device)
            }
            _ => {
                self.asking = Some((device, true));
                None
            }
        }
    }

    /// The question under the cursor, when there is one, for the footer.
    pub fn asking_now(&self, accounts: &[Account]) -> Option<&'static str> {
        let device = self.chosen(accounts)?.device_id.as_str();
        match &self.asking {
            Some((asked, true)) if asked == device => Some("l again logs this account out"),
            _ => None,
        }
    }

    /// The state in words a person reads, rather than the daemon's spelling.
    pub fn state_word(state: AccountState) -> &'static str {
        match state {
            AccountState::LoggedIn => "logged in",
            AccountState::Connected => "connected",
            AccountState::Connecting => "connecting",
            AccountState::Disconnected => "disconnected",
        }
    }

    fn lines(&self, accounts: &[Account], width: usize, s: &Skin) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        if accounts.is_empty() {
            out.push(Line::from(Span::styled(
                " no accounts yet",
                Style::default().fg(s.dim.into()),
            )));
            out.push(Line::from(Span::styled(
                " link a phone from the main menu",
                Style::default().fg(s.faint.into()),
            )));
        }
        for (at, account) in accounts.iter().enumerate() {
            let here = at == self.at;
            let mark = if here { "▸" } else { " " };
            let name = if account.display_name.trim().is_empty() {
                crate::ui::bare_jid(&account.jid)
            } else {
                account.display_name.clone()
            };
            out.push(Line::from(Span::styled(
                format!("{mark} {}", truncate(&name, width.saturating_sub(2))),
                Style::default()
                    .fg(if here { s.accent.into() } else { s.text.into() })
                    .add_modifier(Modifier::BOLD),
            )));
            let phone = crate::ui::phone(&account.phone);
            out.push(Line::from(Span::styled(
                format!(
                    "  {}",
                    truncate(
                        &format!("{} · {}", Self::state_word(account.state), phone),
                        width.saturating_sub(3)
                    )
                ),
                Style::default().fg(if account.state == AccountState::LoggedIn {
                    s.good.into()
                } else {
                    s.dim.into()
                }),
            )));
        }
        out.push(Line::from(Span::styled(
            format!(" {}", "─".repeat(width.saturating_sub(2))),
            Style::default().fg(s.faint.into()),
        )));
        out.push(Line::from(Span::styled(
            " r reconnect · l log out",
            Style::default().fg(s.dim.into()),
        )));
        // the gap is stated rather than hidden: three keys the spec lists have
        // nothing behind them in the protocol
        out.push(Line::from(Span::styled(
            " switching, adding and removing have no command",
            Style::default().fg(s.faint.into()),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin, accounts: &[Account]) {
        let width = WIDTH.min(area.width);
        let lines = self.lines(accounts, width.saturating_sub(2) as usize, s);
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
        let inner = card(buf, rect, "accounts", s);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, name: &str, state: AccountState) -> Account {
        Account {
            device_id: id.into(),
            jid: "919876543210@s.whatsapp.net".into(),
            phone: "919876543210".into(),
            display_name: name.into(),
            state,
            is_business: false,
        }
    }

    #[test]
    fn the_list_says_each_accounts_state_in_words() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let accounts = vec![
            account("dev-1", "Riya", AccountState::LoggedIn),
            account("dev-2", "Sam", AccountState::Disconnected),
        ];
        let card = Accounts::default();
        let (w, h) = (70u16, 16u16);
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        card.draw(&mut buf, Rect::new(0, 0, w, h), s, &accounts);
        let mut all = String::new();
        for y in 0..h {
            for x in 0..w {
                all.push_str(buf[(x, y)].symbol());
            }
            all.push('\n');
        }
        assert!(all.contains("Riya"), "{all}");
        assert!(all.contains("logged in"), "{all}");
        assert!(all.contains("disconnected"), "{all}");
        assert!(all.contains("r reconnect"), "{all}");
        assert!(
            all.contains("no command"),
            "the three keys with nothing behind them are stated, not hidden: {all}"
        );
    }

    #[test]
    fn logging_out_asks_twice_and_reconnecting_does_not() {
        let accounts = vec![account("dev-1", "Riya", AccountState::LoggedIn)];
        let mut card = Accounts::default();
        assert_eq!(card.ask_logout(&accounts), None, "the first press asks");
        assert_eq!(card.asking_now(&accounts), Some("l again logs this account out"));
        assert_eq!(card.ask_logout(&accounts).as_deref(), Some("dev-1"), "the second does it");
        assert_eq!(card.asking_now(&accounts), None, "and the question is gone");
    }

    #[test]
    fn the_cursor_stops_at_both_ends() {
        let accounts = vec![
            account("dev-1", "Riya", AccountState::LoggedIn),
            account("dev-2", "Sam", AccountState::LoggedIn),
        ];
        let mut card = Accounts::default();
        card.up();
        assert_eq!(card.at, 0, "up at the top stays at the top");
        card.down(accounts.len());
        assert_eq!(card.at, 1);
        card.down(accounts.len());
        assert_eq!(card.at, 1, "down at the bottom stays at the bottom");
        assert_eq!(card.chosen(&accounts).map(|a| a.device_id.as_str()), Some("dev-2"));
    }
}
