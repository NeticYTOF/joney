//! Jump to date (ctrl-j): type a day, land on the last message of that day.
//!
//! The window ends at the end of the chosen day in local time, so the first
//! thing on screen is the last thing said that day. Only the characters a date
//! is made of are accepted, because a box that takes anything has to explain
//! later why "tomorow" was not a date.

use chrono::{Local, NaiveDate, TimeZone};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette, truncate};

/// The date box, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct JumpToDate {
    pub input: String,
    /// Why the last attempt did not parse, when it did not.
    pub error: Option<String>,
}

impl JumpToDate {
    pub fn new() -> JumpToDate {
        JumpToDate::default()
    }

    pub fn type_char(&mut self, c: char) {
        if c.is_ascii_digit() || c == '-' {
            self.input.push(c);
            self.error = None;
        }
    }

    pub fn backspace(&mut self) {
        self.input.pop();
        self.error = None;
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }

    /// The last millisecond of the day that was typed, in local time.
    ///
    /// A date that does not exist, or one this machine's timezone cannot place,
    /// is an error with a sentence: guessing a neighbouring day would take the
    /// reader somewhere they did not ask to go.
    pub fn day_end_ms(&self) -> Result<i64, String> {
        let day = NaiveDate::parse_from_str(self.input.trim(), "%Y-%m-%d")
            .map_err(|_| String::from("a date looks like 2026-12-24"))?;
        let end = day
            .and_hms_opt(23, 59, 59)
            .ok_or_else(|| String::from("that day has no end"))?;
        Local
            .from_local_datetime(&end)
            .single()
            .map(|at| at.timestamp_millis())
            .ok_or_else(|| String::from("that date does not exist in this timezone"))
    }

    /// The local day a millisecond timestamp falls on, written the way the box
    /// takes a date. Used to tell whether a jump landed on the day it was asked
    /// for.
    pub fn day_of(ts: i64) -> String {
        Local
            .timestamp_millis_opt(ts)
            .single()
            .map(|at| at.format("%Y-%m-%d").to_string())
            .unwrap_or_default()
    }

    fn lines(&self, width: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            " jump to the last message of a day",
            Style::default().fg(palette::DIM),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(palette::LINE),
        )));
        let typed = if self.input.is_empty() {
            " year-month-day".to_string()
        } else {
            format!(" {}", self.input)
        };
        out.push(Line::from(Span::styled(
            typed,
            if self.input.is_empty() {
                Style::default().fg(palette::FAINT)
            } else {
                Style::default().fg(palette::TEXT)
            },
        )));
        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {}", truncate(error, width)),
                Style::default().fg(palette::DANGER),
            )));
        }
        out.push(Line::from(Span::styled(
            " enter jump · esc cancel",
            Style::default().fg(palette::ACCENT_DIM),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 40.min(area.width);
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

        let block = overlay_block("jump to date");
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike, Timelike};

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

    fn typed(value: &str) -> JumpToDate {
        let mut box_ = JumpToDate::new();
        for c in value.chars() {
            box_.type_char(c);
        }
        box_
    }

    #[test]
    fn a_date_becomes_the_end_of_that_day_in_local_time() {
        let ms = typed("2026-12-24").day_end_ms().expect("a real date");
        let at = Local.timestamp_millis_opt(ms).single().expect("a moment");
        assert_eq!(at.year(), 2026);
        assert_eq!(at.month(), 12);
        assert_eq!(at.day(), 24);
        assert_eq!(at.hour(), 23, "the window ends with the day");
        assert_eq!(at.minute(), 59);
        assert_eq!(at.second(), 59);
    }

    #[test]
    fn anything_that_is_not_a_date_is_a_sentence_not_a_guess() {
        assert_eq!(
            typed("2026-13-24").day_end_ms(),
            Err(String::from("a date looks like 2026-12-24"))
        );
        assert_eq!(
            typed("").day_end_ms(),
            Err(String::from("a date looks like 2026-12-24"))
        );
        assert_eq!(
            typed("24-12-2026").day_end_ms(),
            Err(String::from("a date looks like 2026-12-24")),
            "day-first is refused rather than read as something else"
        );
    }

    #[test]
    fn only_the_characters_of_a_date_are_taken() {
        let mut box_ = JumpToDate::new();
        for c in "20x26/12/24".chars() {
            box_.type_char(c);
        }
        assert_eq!(box_.input, "20261224", "letters and slashes are ignored");
        box_.backspace();
        assert_eq!(box_.input, "2026122");
    }

    #[test]
    fn the_box_shows_what_is_typed_and_what_enter_does() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 20));
        JumpToDate::new().draw(&mut buf, Rect::new(0, 0, 60, 20));
        let drawn = text(&buf, 60, 20);
        assert!(drawn.contains("jump to date"), "{drawn}");
        assert!(drawn.contains("year-month-day"), "{drawn}");
        assert!(drawn.contains("enter jump"), "{drawn}");

        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 20));
        typed("2026-12-24").draw(&mut buf, Rect::new(0, 0, 60, 20));
        assert!(text(&buf, 60, 20).contains("2026-12-24"));
    }
}
