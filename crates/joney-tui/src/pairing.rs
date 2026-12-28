//! The pairing screen (ui-spec 10.2): a code to scan, or a code to type.
//!
//! The sidecar hands over the raw string a phone scans, so the terminal draws
//! the QR itself. The bridge hands over a PNG, which this screen does not decode
//! yet; it says so on the screen rather than drawing nothing.
//!
//! A real WhatsApp code is a 57-module grid, which is 33 cell rows with the quiet
//! zone. On a short terminal that plus the instructions does not fit, and a QR
//! with its bottom cut off is worse than no QR at all: it looks scannable and is
//! not. So the screen spends its height on the code first, then the countdown,
//! then the instructions, and says what it had to leave out.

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
    /// The phone number being typed for pairing by code, empty when the screen is
    /// not asking for one. WhatsApp Web has both ways in, and the daemon already
    /// serves the code flow wherever the session can do it.
    pub phone_entry: String,
}

impl PairingScreen {
    /// A screen for an offer, or `None` when the offer is a session that is
    /// already paired: there is nothing to show, the flow is over.
    pub fn new(offer: &Pairing, now: Instant) -> Option<PairingScreen> {
        match offer {
            Pairing::Paired { .. } => None,
            Pairing::QrCode { code, expires_in } => Some(PairingScreen {
                offer: Offer::Qr {
                    matrix: Matrix::encode(code),
                    note: None,
                },
                expires_in: *expires_in,
                shown_at: now,
                status: String::from("waiting for scan..."),
                refresh_asked: false,
                phone_entry: String::new(),
            }),
            Pairing::Qr {
                png,
                expires_in,
                source,
            } => Some(PairingScreen {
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
                phone_entry: String::new(),
            }),
            Pairing::Code { code, phone } => Some(PairingScreen {
                offer: Offer::Code {
                    code: code.clone(),
                    phone: phone.clone(),
                },
                expires_in: 0,
                shown_at: now,
                status: String::from("enter this on your phone"),
                refresh_asked: false,
                phone_entry: String::new(),
            }),
        }
    }

    /// Seconds left before the code is worthless. Counted from when the screen
    /// was handed the offer, not from a timer, so nothing has to tick.
    pub fn remaining(&self, now: Instant) -> u32 {
        let gone = now
            .duration_since(self.shown_at)
            .as_secs()
            .min(u32::MAX as u64) as u32;
        self.expires_in.saturating_sub(gone)
    }

    /// How wide the code is in cells, quiet zone included, when there is one.
    pub fn code_width(&self) -> Option<u16> {
        match &self.offer {
            Offer::Qr { matrix, .. } => matrix.as_ref().map(|m| m.cell_cols() as u16),
            Offer::Code { .. } => None,
        }
    }

    /// The screen in three parts, so the frame can spend its height on the code
    /// before it spends any on the instructions.
    pub fn parts(&self, now: Instant) -> (Vec<Line<'static>>, Vec<Line<'static>>, Vec<Line<'static>>) {
        let mut header: Vec<Line<'static>> = Vec::new();
        let mut body: Vec<Line<'static>> = Vec::new();
        let mut footer: Vec<Line<'static>> = Vec::new();
        match &self.offer {
            Offer::Qr { matrix, note } => {
                header.push(Line::from(Span::styled(
                    "On your phone: WhatsApp -> Settings -> Linked devices ->",
                    Style::default().fg(palette::TEXT),
                )));
                header.push(Line::from(Span::styled(
                    "Link a device, then scan this code.",
                    Style::default().fg(palette::TEXT),
                )));
                match matrix {
                    Some(m) => {
                        for row in m.rows() {
                            body.push(Line::from(Span::styled(
                                row,
                                Style::default().fg(palette::TEXT),
                            )));
                        }
                    }
                    None => {
                        body.push(Line::from(Span::styled(
                            "no code to draw",
                            Style::default().fg(palette::DANGER),
                        )));
                        if let Some(note) = note {
                            body.push(Line::from(Span::styled(
                                note.clone(),
                                Style::default().fg(palette::FAINT),
                            )));
                        }
                    }
                }
                // A code with no seconds left is not about to refresh, and
                // "refreshes in 0s" can sit there for as long as the daemon
                // takes to send the next one. It says what is true instead.
                let countdown = match (self.remaining(now), self.refresh_asked) {
                    (0, true) => String::from("this code has expired \u{00b7} asking for another"),
                    (0, false) => String::from("this code has expired"),
                    (left, _) => format!("code refreshes in {left}s"),
                };
                footer.push(Line::from(vec![
                    Span::styled(
                        format!("{}  ", self.status),
                        Style::default().fg(palette::DIM),
                    ),
                    Span::styled(countdown, Style::default().fg(palette::WARN)),
                ]));
            }
            Offer::Code { code, phone } => {
                header.push(Line::from(Span::styled(
                    format!("on your phone, for {phone}"),
                    Style::default().fg(palette::TEXT),
                )));
                body.push(Line::from(""));
                body.push(Line::from(Span::styled(
                    code.clone(),
                    Style::default()
                        .fg(palette::ACCENT)
                        .add_modifier(Modifier::BOLD),
                )));
                body.push(Line::from(""));
                footer.push(Line::from(Span::styled(
                    "enter this on your phone",
                    Style::default().fg(palette::DIM),
                )));
            }
        }
        // A number being typed is shown as it is typed: digits that appear
        // nowhere would leave a person pressing keys at a screen that looks dead.
        if !self.phone_entry.is_empty() {
            footer.push(Line::from(Span::styled(
                format!("the number: {}", self.phone_entry),
                Style::default().fg(palette::ACCENT),
            )));
        }
        footer.push(Line::from(Span::styled(
            "[ r ] a new code    [ p ] pair with a code    Esc cancel",
            Style::default().fg(palette::FAINT),
        )));
        (header, body, footer)
    }

    /// Every line, in order. What the tests read and what a frame tall enough to
    /// hold all of it draws.
    pub fn lines(&self, now: Instant) -> Vec<Line<'static>> {
        let (header, body, footer) = self.parts(now);
        let mut all = header;
        all.extend(body);
        all.extend(footer);
        all
    }
}

/// Draw the whole screen. Pairing takes the frame: there is nothing useful
/// behind it until a device is linked.
pub fn draw(frame: &mut Frame<'_>, screen: &PairingScreen) {
    let area = frame.area();
    let now = Instant::now();
    let (header, body, footer) = screen.parts(now);

    let inner_h = area.height.saturating_sub(2) as usize;
    let inner_w = area.width.saturating_sub(4);
    let code_w = screen.code_width().unwrap_or(0);

    // A code that does not fit is not drawn at all: half a QR is a lie.
    let too_narrow = code_w > 0 && code_w > inner_w;
    let too_short = body.len() > inner_h;
    let mut lines: Vec<Line<'static>> = Vec::new();
    if too_short || too_narrow {
        lines.push(Line::from(Span::styled(
            "the code does not fit this terminal",
            Style::default().fg(palette::WARN),
        )));
        lines.push(Line::from(Span::styled(
            format!(
                "it needs {} rows and {} columns, this is {}x{}",
                body.len() + 2,
                code_w + 4,
                area.height,
                area.width
            ),
            Style::default().fg(palette::DIM),
        )));
        lines.push(Line::from(Span::styled(
            "[ r ] a new code    Esc cancel",
            Style::default().fg(palette::FAINT),
        )));
    } else {
        // The code first, then the countdown, then the instructions, so a short
        // terminal loses prose and never the thing the phone has to read. The
        // body is all or nothing: `too_short` above already refused to draw a
        // code that would be cut.
        let mut room = inner_h;
        let body_keep = body.len();
        room -= body_keep;
        let footer_keep = footer.len().min(room);
        room -= footer_keep;
        let header_keep = header.len().min(room);
        lines.extend(header.into_iter().take(header_keep));
        lines.extend(body.into_iter().take(body_keep));
        lines.extend(footer.into_iter().take(footer_keep));
    }

    let needed = (lines.len() + 2) as u16;
    let height = needed.min(area.height);
    let width = (code_w + 6).max(48).min(area.width);
    let box_area = Rect {
        x: area.width.saturating_sub(width) / 2,
        y: area.height.saturating_sub(height) / 2,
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
        x: box_area.x + 1,
        y: box_area.y + 1,
        width: box_area.width.saturating_sub(2),
        height: box_area.height.saturating_sub(2),
    };
    frame.render_widget(
        Paragraph::new(lines)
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
        .expect("a code offer always draws a screen")
    }

    /// A code the size WhatsApp actually sends: 57 modules a side.
    fn big_screen() -> PairingScreen {
        let mut code = String::from("2@");
        while code.len() < 220 {
            code.push_str("Ab3+/xYz09,");
        }
        PairingScreen::new(
            &Pairing::QrCode {
                code,
                expires_in: 20,
            },
            Instant::now(),
        )
        .expect("a code offer always draws a screen")
    }

    fn render(screen: &PairingScreen, w: u16, h: u16) -> String {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("terminal");
        terminal.draw(|f| draw(f, screen)).expect("draw");
        let buffer = terminal.backend().buffer().clone();
        let mut flat = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                flat.push_str(buffer[(x, y)].symbol());
            }
            flat.push('\n');
        }
        flat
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
    fn a_png_offer_says_so_instead_of_drawing_nothing() {
        let s = PairingScreen::new(
            &Pairing::Qr {
                png: vec![1, 2, 3],
                expires_in: 30,
                source: "http://127.0.0.1:3000/statics/qr.png".into(),
            },
            Instant::now(),
        )
        .expect("a code offer always draws a screen");
        let text = plain(&s.lines(Instant::now()));
        assert!(text.contains("PNG"));
        assert!(text.contains("no code to draw"));
    }

    /// A code that has run out says so rather than counting down to nothing:
    /// "refreshes in 0s" stayed on the screen for as long as the next code took
    /// to arrive, which is not a sentence that can be true for a minute.
    #[test]
    fn an_expired_code_says_it_has_expired() {
        let mut s = screen();
        let later = s.shown_at + Duration::from_secs(31);

        let text = plain(&s.lines(later));
        assert!(
            text.contains("this code has expired"),
            "the code is out of time: {text}"
        );
        assert!(
            !text.contains("refreshes in 0s"),
            "and it does not count down to nothing: {text}"
        );

        // Once the box has asked for another, the screen says that too.
        s.refresh_asked = true;
        let text = plain(&s.lines(later));
        assert!(
            text.contains("asking for another"),
            "the screen says a new one was asked for: {text}"
        );
    }

    #[test]
    fn a_pairing_code_is_shown_with_the_number_it_is_for() {
        let s = PairingScreen::new(
            &Pairing::Code {
                code: "ABCD-1234".into(),
                phone: "+919999999999".into(),
            },
            Instant::now(),
        )
        .expect("a code offer always draws a screen");
        let text = plain(&s.lines(Instant::now()));
        assert!(text.contains("ABCD-1234"));
        assert!(text.contains("+919999999999"));
    }

    fn plain(lines: &[Line<'_>]) -> String {
        lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|sp| sp.content.to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_tall_terminal_gets_the_code_the_countdown_and_the_instructions() {
        let flat = render(&big_screen(), 100, 50);
        assert!(flat.contains("Pair this device"));
        assert!(flat.contains("Linked devices"), "instructions fit in 50 rows");
        assert!(flat.contains("code refreshes in"));
        assert!(flat.contains('█') || flat.contains('▀') || flat.contains('▄'));
    }

    #[test]
    fn a_short_terminal_keeps_the_code_and_drops_the_prose() {
        // The code is 35 cell rows, so a 38-row terminal holds it and one more
        // line, and that line is the countdown: the prose is what goes.
        let flat = render(&big_screen(), 100, 38);
        assert!(flat.contains('█') || flat.contains('▀') || flat.contains('▄'));
        assert!(!flat.contains("Linked devices"), "the prose is what goes");
        assert!(flat.contains("code refreshes in"), "the countdown stays");
    }

    #[test]
    fn a_terminal_too_small_for_the_code_says_so_and_draws_no_half_code() {
        let flat = render(&big_screen(), 60, 20);
        assert!(flat.contains("does not fit"));
        assert!(
            !flat.contains('█') && !flat.contains('▀') && !flat.contains('▄'),
            "a clipped code is worse than none"
        );
    }
}
