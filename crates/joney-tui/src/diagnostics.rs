//!
//! Diagnostics (ui-spec 10.23): what this terminal knows about itself.
//!
//! Every line here is something the daemon actually reported. A field it has not
//! answered yet is shown as unknown rather than as a zero, because a zero reads
//! as a fact and "not answered yet" does not.

use joney_protocol::{DaemonStatus, StorageInfo};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::themes::Skin;
use crate::ui::{card, truncate};

/// The card, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct Diagnostics {
    /// Whether the cache clear has been asked about and is waiting for the
    /// second press the card's own line promises.
    pub asking_clear: bool,
    pub status: Option<DaemonStatus>,
    pub storage: Option<StorageInfo>,
    pub error: Option<String>,
}

impl Diagnostics {
    /// A card that has asked and is waiting.
    pub fn loading() -> Diagnostics {
        Diagnostics::default()
    }

    pub fn set_status(&mut self, status: DaemonStatus) {
        self.status = Some(status);
    }

    pub fn set_storage(&mut self, storage: StorageInfo) {
        self.storage = Some(storage);
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }

    /// A byte count as a person reads it.
    pub fn size(bytes: u64) -> String {
        const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
        let mut value = bytes as f64;
        let mut unit = 0;
        while value >= 1024.0 && unit + 1 < UNITS.len() {
            value /= 1024.0;
            unit += 1;
        }
        if unit == 0 {
            format!("{bytes} B")
        } else if value >= 10.0 {
            format!("{value:.0} {}", UNITS[unit])
        } else {
            format!("{value:.1} {}", UNITS[unit])
        }
    }

    fn lines(&self, width: usize, s: &Skin) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {error}"),
                Style::default().fg(s.bad.into()),
            )));
            return out;
        }

        let row = |label: &'static str, value: String, tone: ratatui::style::Color| {
            Line::from(vec![
                Span::styled(
                    format!(" {label:<12}"),
                    Style::default().fg(s.dim.into()),
                ),
                Span::styled(
                    truncate(&value, width.saturating_sub(14)),
                    Style::default().fg(tone),
                ),
            ])
        };

        match &self.status {
            None => out.push(row("daemon", "asking…".to_string(), s.faint.into())),
            Some(status) => {
                out.push(row(
                    "daemon",
                    if status.version.is_empty() {
                        "version unknown".to_string()
                    } else {
                        format!("{} on {}", status.version, status.socket)
                    },
                    s.text.into(),
                ));
                out.push(row(
                    "session",
                    match (status.ws_connected, status.bridge_reachable) {
                        (true, _) => "connected".to_string(),
                        (false, true) => "reconnecting".to_string(),
                        (false, false) => "offline".to_string(),
                    },
                    if status.ws_connected {
                        s.good.into()
                    } else {
                        s.warn.into()
                    },
                ));
                out.push(row(
                    "messages",
                    format!("{} stored", status.messages_stored),
                    s.text.into(),
                ));
                out.push(row(
                    "chats",
                    format!("{} stored", status.chats_stored),
                    s.text.into(),
                ));
                out.push(row(
                    "events",
                    format!("{} since start", status.events_since_start),
                    s.text.into(),
                ));
            }
        }

        match &self.storage {
            None => out.push(row("storage", "asking…".to_string(), s.faint.into())),
            Some(storage) => {
                out.push(row(
                    "database",
                    Self::size(storage.db_bytes),
                    s.text.into(),
                ));
                out.push(row(
                    "media",
                    format!(
                        "{} in {} files",
                        Self::size(storage.media_bytes),
                        storage.media_files
                    ),
                    s.text.into(),
                ));
            }
        }
        out.push(row(
            "clear",
            "x clears the downloaded files, after a second press".to_string(),
            s.faint.into(),
        ));
        out.push(Line::from(Span::styled(
            " esc closes",
            Style::default().fg(s.dim.into()),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin) {
        let width = 60.min(area.width);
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

        let inner = card(buf, rect, "diagnostics", s);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_says_the_key_that_clears_the_cache() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Diagnostics::loading();
        card.set_storage(StorageInfo {
            media_bytes: 1024,
            media_files: 3,
            ..Default::default()
        });
        let text = drawn(&card, 70, 24, s);
        assert!(
            text.contains("x clears the downloaded files"),
            "the card names the key that clears the cache: {text}"
        );
    }

    fn drawn(card: &Diagnostics, width: u16, height: u16, s: &Skin) -> String {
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
    fn a_card_that_has_not_answered_says_it_is_asking_and_never_zero() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let card = Diagnostics::loading();
        let all = drawn(&card, 70, 20, s);
        assert!(all.contains("asking"), "{all}");
        assert!(!all.contains(" 0 "), "an unanswered count is not a zero: {all}");
    }

    #[test]
    fn the_card_reports_what_the_daemon_said() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Diagnostics::loading();
        card.set_status(DaemonStatus {
            version: "0.1.0".into(),
            socket: "\\\\.\\pipe\\joney".into(),
            ws_connected: true,
            messages_stored: 12480,
            chats_stored: 37,
            events_since_start: 512,
            ..Default::default()
        });
        card.set_storage(StorageInfo {
            db_bytes: 5 * 1024 * 1024,
            media_bytes: 1024,
            media_files: 3,
            ..Default::default()
        });
        let all = drawn(&card, 70, 20, s);
        assert!(all.contains("0.1.0"), "{all}");
        assert!(all.contains("connected"), "{all}");
        assert!(all.contains("12480"), "{all}");
        assert!(all.contains("37"), "{all}");
        assert!(all.contains("5.0 MB"), "the database size: {all}");
        assert!(all.contains("1.0 KB in 3 files"), "{all}");
    }

    #[test]
    fn an_offline_session_is_not_drawn_as_connected() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Diagnostics::loading();
        card.set_status(DaemonStatus {
            ws_connected: false,
            bridge_reachable: false,
            ..Default::default()
        });
        let all = drawn(&card, 70, 20, s);
        assert!(all.contains("offline"), "{all}");
        assert!(!all.contains("connected"), "{all}");
    }

    #[test]
    fn a_size_reads_the_way_a_person_says_it() {
        assert_eq!(Diagnostics::size(0), "0 B");
        assert_eq!(Diagnostics::size(1024), "1.0 KB");
        assert_eq!(Diagnostics::size(10 * 1024), "10 KB");
        assert_eq!(Diagnostics::size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    #[test]
    fn a_failure_is_a_sentence() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = Diagnostics::loading();
        card.set_error("the daemon did not answer".into());
        assert!(drawn(&card, 70, 20, s).contains("did not answer"));    }
}
