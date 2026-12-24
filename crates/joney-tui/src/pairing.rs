//! The pairing screen (ui-spec 10.2): a code to scan, or a code to type.
//!
//! The sidecar hands over the raw string a phone scans, so the terminal draws
//! the QR itself. The bridge hands over a PNG, which this screen does not decode
//! yet; it says so on the screen rather than drawing nothing.

use std::time::Instant;

use joney_protocol::Pairing;
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};

use crate::qr::Matrix;
use crate::ui::palette;

/// What is on the screen.
pub enum Offer {
    /// A QR, encoded here. `matrix` is `None` when the string did not encode.
    Qr {
        matrix: Option<Matrix>,
        note: Option<String>,
    },
    /// A pairing code to type on the phone.
    Code { code: String, phone: String },
}

/// One pairing attempt.
pub struct PairingScreen {
    pub offer: Offer,
    pub expires_in: u32,
    pub shown_at: Instant,
    pub status: String,
    /// Whether a fresh code has already been asked for after this one expired,
    /// so a screen that sits on an old code asks once and not every tick.
    pub refresh_asked: bool,
}

impl PairingScreen {
    pub fn new(offer: &Pairing, now: Instant) -> PairingScreen {
        match offer {
            Pairing::QrCode { code, expires_in } => PairingScreen {
                offer: Offer::Qr {
                    matrix: Matrix::encode(code),
                    note: None,
                },
                expires_in: *expires_in,
                shown_at: now,
                status: String::from("waiting for scan..."),
                refresh_asked: false,
            },
            Pairing::Qr {
                png,
                expires_in,
                source,
            } => PairingScreen {
                offer: Offer::Qr {
                    matrix: None,
                    note: Some(format!(
                        "this host sent a PNG ({} bytes) from {}",
                        png.len(),
                        source
                    )),
                },
                expires_in: *expires_in,
                shown_at: now,
                status: String::from("waiting for scan..."),
                refresh_asked: false,
            },
            Pairing::Code { code, phone } => PairingScreen {
                offer: Offer::Code {
                    code: code.clone(),
                    phone: phone.clone(),
                },
                expires_in: 0,
                shown_at: now,
                status: String::from("enter this on your phone"),
                refresh_asked: false,
            },
        }
    }

    /// Seconds left before the code is worthless. Counted from when the screen
    /// was handed the offer, not from a timer, so nothing has to tick.
    pub fn remaining(&self, now: Instant) -> u32 {
        let gone = now.duration_since(self.shown_at).as_secs().min(u32::MAX as u64) as u32;
        self.expires_in.saturating_sub(gone)
    }

    /// The lines the screen shows, without the frame around them.
    pub fn lines(&self, now: Instant) -> Vec<Line<'static>> {
        let mut lines: Vec<Line<'static>> = Vec::new();
        match &self.offer {
            Offer::Qr { matrix, note } => {
                lines.push(Line::from(Span::styled(
                    "On your phone: WhatsApp -> Settings -> Linked devices ->",
                    Style::default().fg(palette::TEXT),
                )));
                lines.push(Line::from(Span::styled(
                    "Link a device, then scan this code.",
                    Style::default().fg(palette::TEXT),
                )));
                lines.push(Line::from(""));
                match matrix {
                    Some(m) => {
                        for row in m.rows() {
                            lines.push(Line::from(Span::styled(
                                row,
                                Style::default().fg(palette::TEXT),
                            )));
                        }
                    }
                    None => {
                        lines.push(Line::from(Span::styled(
                            "no code to draw",
                            Style::default().fg(palette::DANGER),
                        )));
                        if let Some(note) = note {
                            lines.push(Line::from(Span::styled(
                                note.clone(),
                                Style::default().fg(palette::FAINT),
                            )));
                        }
                        lines.push(Line::from(Span::styled(
                            "[ p ] pair with a phone number instead",
                            Style::default().fg(palette::DIM),
                        )));
                    }
                }
                lines.push(Line::from(""));
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{}  ", self.status),
                        Style::default().fg(palette::DIM),
                    ),
                    Span::styled(
                        format!("code refreshes in {}s", self.remaining(now)),
                        Style::default().fg(palette::WARN),
                    ),
                ]));
            }
            Offer::Code { code, phone } => {
                lines.push(Line::from(Span::styled(
                    format!("on your phone, for {phone}"),
                    Style::default().fg(palette::TEXT),
                )));
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    code.clone(),
                    Style::default()
                        .fg(palette::ACCENT)
                        .add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "enter this on your phone",
                    Style::default().fg(palette::DIM),
                )));
            }
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "[ r ] a new code    [ p ] pair with a code    Esc cancel",
            Style::default().fg(palette::FAINT),
        )));
        lines
    }
}

/// Draw the whole screen. Pairing takes the frame: there is nothing useful
/// behind it until a device is linked.
pub fn draw(frame: &mut Frame<'_>, screen: &PairingScreen) {
    let area = frame.area();
    let width = area.width.saturating_sub(8).min(72).max(40).min(area.width);
    let height = area.height.saturating_sub(2).min(30).min(area.height);
    let box_area = Rect {
        x: (area.width.saturating_sub(width)) / 2,
        y: (area.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(
        Block::default()
            .style(Style::default().bg(palette::GROUND))
            .title(Line::from(Span::styled(
                " Pair this device ",
                Style::default().fg(palette::ACCENT),
            )))
            .borders(ratatui::widgets::Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(palette::LINE)),
        box_area,
    );
    let inner = Rect {
        x: box_area.x + 2,
        y: box_area.y + 1,
        width: box_area.width.saturating_sub(4),
        height: box_area.height.saturating_sub(2),
    };
    frame.render_widget(
        Paragraph::new(screen.lines(Instant::now()))
            .style(Style::default().fg(palette::TEXT).bg(palette::GROUND))
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: false }),
        inner,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn screen() -> PairingScreen {
        PairingScreen::new(
            &Pairing::QrCode {
                code: "2@abcdefghij,ABCDEFGHIJ,0123456789".into(),
                expires_in: 30,
            },
            Instant::now(),
        )
    }

    #[test]
    fn a_sidecar_qr_becomes_a_matrix_and_a_countdown() {
        let s = screen();
        match &s.offer {
            Offer::Qr { matrix, note } => {
                assert!(matrix.is_some(), "the raw string should encode");
                assert!(note.is_none());
            }
            Offer::Code { .. } => panic!("a QrCode offer must draw a QR"),
        }
        assert_eq!(s.remaining(Instant::now()), 30);
    }

    #[test]
    fn the_countdown_counts_down_and_stops_at_zero() {
        let s = screen();
        let later = s.shown_at + Duration::from_secs(12);
        assert_eq!(s.remaining(later), 18);
        let gone = s.shown_at + Duration::from_secs(90);
        assert_eq!(s.remaining(gone), 0);
    }

    #[test]
    fn the_lines_carry_the_instructions_and_the_quiet_zone() {
        let s = screen();
        let lines = s.lines(Instant::now());
        let text: String = lines
            .iter()
            .map(|l| l.spans.iter().map(|sp| sp.content.to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Linked devices"));
        assert!(text.contains("code refreshes in 30s"));
        assert!(text.contains('\u{2588}') || text.contains('\u{2580}') || text.contains('\u{2584}'));
    }

    #[test]
    fn a_png_offer_says_so_instead_of_drawing_nothing() {
        let s = PairingScreen::new(
            &Pairing::Qr {
                png: vec![1, 2, 3],
                expires_in: 30,
                source: "http://127.0.0.1:3000/statics/qr.png".into(),
            },
            Instant::now(),
        );
        let text: String = s
            .lines(Instant::now())
            .iter()
            .map(|l| l.spans.iter().map(|sp| sp.content.to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("PNG"));
        assert!(text.contains("pair with a phone number"));
    }

    #[test]
    fn a_pairing_code_is_shown_with_the_number_it_is_for() {
        let s = PairingScreen::new(
            &Pairing::Code {
                code: "ABCD-1234".into(),
                phone: "+919999999999".into(),
            },
            Instant::now(),
        );
        let text: String = s
            .lines(Instant::now())
            .iter()
            .map(|l| l.spans.iter().map(|sp| sp.content.to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("ABCD-1234"));
        assert!(text.contains("+919999999999"));
    }

    #[test]
    fn the_screen_renders_a_scannable_grid_inside_its_frame() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let s = screen();
        let mut terminal = Terminal::new(TestBackend::new(72, 30)).expect("terminal");
        terminal.draw(|f| draw(f, &s)).expect("draw");
        let buffer = terminal.backend().buffer().clone();
        let mut flat = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                flat.push_str(buffer[(x, y)].symbol());
            }
            flat.push('\n');
        }
        // The frame, the instructions and a block-character code all have to be
        // on the screen at once, or the person cannot scan it.
        assert!(flat.contains("Pair this device"));
        assert!(flat.contains("Linked devices"));
        assert!(flat.contains('\u{2588}') || flat.contains('\u{2580}') || flat.contains('\u{2584}'));
        assert!(flat.contains("code refreshes in"));
        eprintln!("{flat}");
    }
}

