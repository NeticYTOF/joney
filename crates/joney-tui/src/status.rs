//! Posting a status: words, a photo or a video, sent to the account's own audience.
//!
//! The audience is the phone's status privacy, which this client reads on the
//! settings card and never sets, so the composer says nothing about who will see
//! it: a guess there would be a privacy claim. Reading other people's statuses is
//! not built and cannot be from a linked device: the daemon refuses `status_list`
//! with exactly that reason (spec 3.2).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::overlay::wrap;
use crate::tile::centred;
use crate::themes::Skin;
use crate::ui::{card, truncate};

/// The most characters one text status can carry: WhatsApp's own limit,
/// counted in characters rather than bytes, so a status of two-byte characters
/// is not refused for being twice its size.
pub const MAX_STATUS_CHARS: usize = 700;

/// The composer, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct StatusComposer {
    pub text: String,
    /// A photo or video to post with the text, when one was attached.
    pub path: Option<String>,
    /// Why the last attempt failed, when it did.
    pub error: Option<String>,
    /// Who will see this status, once the phone has said: the rule's own word
    /// and how many people it lists.
    pub audience: Option<(String, u32)>,
}

impl StatusComposer {
    pub fn new() -> StatusComposer {
        StatusComposer::default()
    }

    pub fn type_char(&mut self, c: char) {
        self.text.push(c);
        self.error = None;
    }

    pub fn backspace(&mut self) {
        self.text.pop();
        self.error = None;
    }

    /// A status needs words or a picture. A photo with no caption is a normal
    /// status, and a status of spaces is not a status at all.
    pub fn can_post(&self) -> bool {
        !self.text.trim().is_empty() || self.path.is_some()
    }

    /// The most characters this status can carry. A text status takes 700, but
    /// a photo's words are a caption and WhatsApp takes 1024 of those, so the
    /// limit follows what is being posted rather than refusing a photo status
    /// at the shorter number.
    pub fn limit(&self) -> usize {
        if self.path.is_some() {
            crate::app::MAX_CAPTION_CHARS
        } else {
            MAX_STATUS_CHARS
        }
    }

    /// Whether the words are longer than this status can carry.
    pub fn too_long(&self) -> bool {
        self.text.trim().chars().count() > self.limit()
    }

    pub fn attach(&mut self, path: std::path::PathBuf) {
        self.path = Some(path.to_string_lossy().into_owned());
        self.error = None;
    }

    /// The file's own name, for the line that says what is attached.
    pub fn attached_name(&self) -> Option<String> {
        self.path.as_ref().map(|path| {
            std::path::Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone())
        })
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }

    /// What the phone says about who sees a status. The rule is WhatsApp's own
    /// word and is shown as it came, because this client does not get to rename
    /// the audience the phone chose.
    pub fn set_audience(&mut self, rule: String, listed: u32) {
        let rule = rule.trim().to_string();
        if !rule.is_empty() {
            self.audience = Some((rule, listed));
        }
    }

    /// The line that says who sees this status.
    pub fn audience_line(&self) -> String {
        match &self.audience {
            None => String::from(" your status goes to the audience set on your phone"),
            Some((rule, 0)) => format!(" your status goes to {rule}"),
            Some((rule, n)) => format!(" your status goes to {rule} ({n} chosen)"),
        }
    }

    fn lines(&self, width: usize, rows: usize, s: &Skin) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            self.audience_line(),
            Style::default().fg(s.dim.into()),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(s.line.into()),
        )));

        if let Some(name) = self.attached_name() {
            out.push(Line::from(Span::styled(
                format!(" attached {}", truncate(&name, width.saturating_sub(10))),
                Style::default().fg(s.dim.into()),
            )));
        }
        if self.text.is_empty() {
            out.push(Line::from(Span::styled(
                if self.path.is_some() {
                    " add a caption, or post it as it is"
                } else {
                    " type your status"
                },
                Style::default().fg(s.faint.into()),
            )));
        } else {
            // The text wraps rather than scrolling sideways: a status is short,
            // and a line that runs off the box hides what is being posted.
            //
            // The box is only as tall as the frame allows, and the keys under the
            // text have to stay: a status at its 700 character limit filled the
            // box to the bottom and took "enter post" and "esc cancel" off it
            // with the text. So the words get the rows left over, and they keep
            // the end of what was typed rather than the start, because the next
            // character goes on at the end. The first line shown says it is not
            // the first line.
            let fixed = 4
                + usize::from(self.attached_name().is_some())
                + usize::from(self.error.is_some());
            let budget = rows.saturating_sub(fixed).max(1);
            let mut wrapped = wrap(&self.text, width.saturating_sub(1));
            let cut = wrapped.len() > budget;
            if cut {
                wrapped = wrapped.split_off(wrapped.len() - budget);
            }
            for (n, line) in wrapped.iter().enumerate() {
                let words = if cut && n == 0 {
                    format!("…{}", truncate(line, width.saturating_sub(2)))
                } else {
                    line.clone()
                };
                out.push(Line::from(Span::styled(
                    format!(" {words}"),
                    Style::default().fg(s.text.into()),
                )));
            }
        }

        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {}", truncate(error, width)),
                Style::default().fg(s.bad.into()),
            )));
        }
        out.push(Line::from(Span::styled(
            " enter post · esc cancel",
            Style::default().fg(s.dim.into()),
        )));
        // Said on its own line, because the box is 56 cells wide and a longer
        // line would be cut off at the exact word that matters.
        out.push(Line::from(Span::styled(
            " ctrl-a attach a photo or a video",
            Style::default().fg(s.faint.into()),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin) {
        let width = 56.min(area.width);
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

        let inner = card(buf, rect, "post a status", s);
        Paragraph::new(lines).render(inner, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_audience_the_phone_sent_is_drawn_in_the_phones_own_word() {
        let mut card = StatusComposer::new();
        assert_eq!(
            card.audience_line(),
            " your status goes to the audience set on your phone",
            "before an answer the card says only what it knows"
        );
        card.set_audience(String::from("contacts"), 0);
        assert_eq!(card.audience_line(), " your status goes to contacts");
        card.set_audience(String::from("allowlist"), 12);
        assert_eq!(card.audience_line(), " your status goes to allowlist (12 chosen)");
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
    fn an_empty_composer_asks_for_text_and_posts_nothing() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let composer = StatusComposer::new();
        assert!(!composer.can_post());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        composer.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("post a status"), "{drawn}");
        assert!(drawn.contains("type your status"), "{drawn}");
        assert!(drawn.contains("esc cancel"), "{drawn}");
        assert!(drawn.contains("ctrl-a attach a photo or a video"), "{drawn}");
    }

    #[test]
    fn the_composer_shows_the_words_that_will_be_posted() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut composer = StatusComposer::new();
        for c in "shipping the tile fix".chars() {
            composer.type_char(c);
        }
        assert!(composer.can_post());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        composer.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        assert!(text(&buf, 70, 20).contains("shipping the tile fix"));
        composer.backspace();
        assert_eq!(composer.text, "shipping the tile fi");
    }

    #[test]
    fn an_attached_photo_is_named_and_can_be_posted_without_a_caption() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut composer = StatusComposer::new();
        assert!(!composer.can_post(), "nothing to post yet");
        composer.attach(std::path::PathBuf::from("C:\\photos\\sunset.jpg"));
        assert!(composer.can_post(), "a photo with no caption is a status");
        assert_eq!(composer.attached_name().as_deref(), Some("sunset.jpg"));
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        composer.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(drawn.contains("attached sunset.jpg"), "{drawn}");
        assert!(drawn.contains("post it as it is"), "{drawn}");
    }

    #[test]
    fn spaces_alone_are_not_a_status() {
        let mut composer = StatusComposer::new();
        composer.type_char(' ');
        composer.type_char(' ');
        assert!(!composer.can_post(), "a status of spaces says nothing");
    }

    #[test]
    fn a_failure_is_a_sentence_on_the_card() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut composer = StatusComposer::new();
        composer.type_char('h');
        composer.set_error("a status needs some text".into());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        composer.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        assert!(text(&buf, 70, 20).contains("a status needs some text"));
        composer.type_char('i');
        assert_eq!(composer.error, None, "typing clears the last failure");
    }

    /// The box is only as tall as the frame allows. A status at the 700 character
    /// limit filled it to the bottom and took the keys under the words off the
    /// card, which are the ones that post it or cancel it.
    #[test]
    fn a_status_at_the_limit_keeps_the_keys_and_the_end_of_the_words() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut composer = StatusComposer::new();
        for c in "word ".repeat(140).chars() {
            composer.type_char(c);
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, 64, 16));
        composer.draw(&mut buf, Rect::new(0, 0, 64, 16), s);
        let drawn = text(&buf, 64, 16);
        for row in drawn.lines() {
            println!("|{row}|");
        }
        assert!(drawn.contains("enter post"), "the keys stay: {drawn}");
        assert!(drawn.contains("ctrl-a attach"), "both of them: {drawn}");
        assert!(drawn.contains("…"), "and the cut is marked: {drawn}");

        // A tall frame holds the whole status, so nothing is cut and the first
        // words are on screen.
        let mut tall_buf = Buffer::empty(Rect::new(0, 0, 64, 40));
        composer.draw(&mut tall_buf, Rect::new(0, 0, 64, 40), s);
        let tall = text(&tall_buf, 64, 40);
        assert!(
            !tall.contains("…"),
            "nothing is cut on a tall frame: {tall}"
        );
    }
}
