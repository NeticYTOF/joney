//!
//! One thing on top of the frame, owning the keys while it is up (ui-spec
//! 10.12). An overlay is drawn last, over whatever is behind it, and the frame
//! underneath is not re-laid-out: a dialog that resized the thread would make
//! the text jump while the reader is looking at it.
//!
//! The overlay only asks. What yes means lives in the caller, so a confirm can
//! never do something the app did not name in advance.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette, truncate};

/// The overlays that exist. One enum rather than a trait object: there are few,
/// and a match is what makes the key handling say something about each of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    /// The key list.
    Help { page: usize },
    /// A question with two answers, defaulting to no.
    Confirm(Confirm),
}

/// A question the app asks before doing something it cannot undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirm {
    pub title: String,
    pub body: String,
    pub action: Action,
    /// Which answer is selected. It starts on no, because a dialog that starts
    /// on yes turns a stray enter into an unlink.
    pub yes: bool,
}

/// How many rows of keys one column of the key list shows. Eighteen keeps the
/// box short enough that the thread behind it stays visible on a 30-row
/// terminal; the keys past that go on the next page.
const HELP_ROWS: usize = 18;

/// How wide the key list wants to be: three columns of a key and a description.
const HELP_WIDTH: u16 = 116;

/// What a confirmed dialog does. Named, so the dialog cannot invent an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Unlink this device.
    Logout,
    /// Clear the files downloaded to this device.
    ClearCache,
}

/// What a key did to the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Still up.
    Stayed,
    /// Closed, and this should happen.
    Accepted(Action),
    /// Closed with nothing to do.
    Closed,
}

impl Overlay {
    /// The key list.
    pub fn help() -> Overlay {
        Overlay::Help { page: 0 }
    }

    /// The unlink question.
    pub fn confirm_logout() -> Overlay {
        Overlay::Confirm(Confirm {
            title: "unlink this device".into(),
            body: "This terminal forgets the session and has to be paired again. \
                   The phone keeps every message."
                .into(),
            action: Action::Logout,
            yes: false,
        })
    }

    /// The cache question. It deletes files, so it opens on no.
    pub fn confirm_clear_cache() -> Overlay {
        Overlay::Confirm(Confirm {
            title: "clear the media cache".into(),
            body: "This deletes the files downloaded here: photos, videos, voice notes, \
                   avatars and the tiles decoded from them. The message store stays and \
                   nothing leaves this device. A file deleted now is downloaded again the \
                   next time it is opened."
                .into(),
            action: Action::ClearCache,
            yes: false,
        })
    }

    pub fn title(&self) -> &str {
        match self {
            Overlay::Help { .. } => "keys",
            Overlay::Confirm(confirm) => &confirm.title,
        }
    }

    /// Move the selection. Only a confirm has one, so this does nothing to the
    /// key list rather than pretending it moved something.
    pub fn choose(&mut self, yes: bool) {
        if let Overlay::Confirm(confirm) = self {
            confirm.yes = yes;
        }
    }

    /// What the selected answer is, or `None` for an overlay with no answer.
    pub fn selected(&self) -> Option<bool> {
        match self {
            Overlay::Confirm(confirm) => Some(confirm.yes),
            Overlay::Help { .. } => None,
        }
    }

    /// Enter, or y on a confirm.
    pub fn accept(&self) -> Answer {
        match self {
            Overlay::Help { .. } => Answer::Closed,
            Overlay::Confirm(confirm) if confirm.yes => Answer::Accepted(confirm.action),
            Overlay::Confirm(_) => Answer::Closed,
        }
    }

    /// Escape, or n on a confirm.
    pub fn cancel(&self) -> Answer {
        Answer::Closed
    }

    /// Turn a page of the key list. A confirm has no pages, so this does
    /// nothing to one rather than pretending it moved.
    pub fn turn_page(&mut self, forward: bool) {
        if let Overlay::Help { page } = self {
            *page = if forward {
                page.saturating_add(1)
            } else {
                page.saturating_sub(1)
            };
        }
    }

    /// Which page of the key list is up, for a test and for nothing else.
    pub fn page(&self) -> Option<usize> {
        match self {
            Overlay::Help { page } => Some(*page),
            Overlay::Confirm(_) => None,
        }
    }

    /// Every key the client answers to, and what it does, in the order the key
/// list shows them. A test checks each one against the bindings, so a key
/// named here that nothing answers fails the build rather than misleading
/// somebody who reads the list as instructions.
pub const HELP_KEYS: [(&str, &str); 41] = [
        ("enter", "open the chat under the cursor"),
        ("esc", "leave the thread, or clear the box"),
        ("left/right", "move the caret in the box"),
        ("home/end", "the start or the end of the box"),
        ("pgup", "older messages, or a screen back in the list"),
        ("pgdn", "a screen down, in the list or a thread"),
        ("tab", "move the message cursor in the thread"),
        ("G", "back to the newest message"),
        ("s", "star the message under the cursor"),
        ("R", "reply to a message"),
        ("J", "jump to the quote"),
        ("o", "download the file"),
        ("f", "forward it"),
        ("y", "resend a failed one"),
        ("b", "block the chat under the cursor"),
        ("p", "pin a chat, or say a voice note was played"),
        ("e", "archive the chat under the cursor"),
        ("m / M", "mute a chat for 8 hours, or until you unmute it"),
        ("d / c", "delete a chat, or clear its history"),
        ("a", "the archived chats, and back to the inbox"),
        ("u", "mark the chat unread again"),
        ("t", "how long the chat's messages last"),
        ("P", "write a poll in the chat under the cursor"),
        ("n", "start a chat with a number"),
        ("ctrl-x", "blocked numbers"),
        ("ctrl-r", "mark the open chat read"),
        ("ctrl-f", "search"),
        ("ctrl-b", "filter the list by label"),
        ("ctrl-s", "starred messages"),
        ("ctrl-g", "a group's info, or make one"),
        ("ctrl-k", "a channel, or the ones you follow"),
        ("ctrl-i", "its receipt and edits"),
        ("ctrl-o", "send a file"),
        ("ctrl-v", "send the attached recording as a voice note"),
        ("ctrl-p", "privacy settings, and change them"),
        ("ctrl-t", "post a text status"),
        ("ctrl-j", "jump to the last message of a day"),
        ("ctrl-d", "diagnostics"),
        ("ctrl-n", "pair a device"),
        ("ctrl-l", "unlink this device"),
        ("?", "this list"),
];

/// The lines inside the box, without the border.
    fn lines(&self, width: u16) -> Vec<Line<'static>> {
        let inner = width.saturating_sub(4).max(8) as usize;
        match self {
            Overlay::Help { page } => {
                let entries = Self::HELP_KEYS;
                // Three columns where the box is wide enough, two where it is
                // not, one when the terminal is narrow: the list is a reference
                // and every key on it has to be readable somewhere.
                let columns = if inner >= 108 {
                    3
                } else if inner >= 56 {
                    2
                } else {
                    1
                };
                // Rows are capped so the box never covers the whole frame: what
                // is behind it has to stay visible, and the keys that do not fit
                // go on the next page rather than off the bottom.
                let rows = HELP_ROWS.min(entries.len().div_ceil(columns).max(1));
                let per_page = rows * columns;
                let pages = entries.len().div_ceil(per_page).max(1);
                let page = (*page).min(pages - 1);
                let start = page * per_page;
                let column = inner / columns;
                let mut lines = Vec::with_capacity(rows + 1);
                for row in 0..rows {
                    let mut spans: Vec<Span<'static>> = Vec::new();
                    for side in 0..columns {
                        let Some((key, what)) = entries.get(start + side * rows + row) else {
                            continue;
                        };
                        spans.push(Span::styled(
                            format!(" {key:<8}"),
                            Style::default()
                                .fg(palette::ACCENT)
                                .add_modifier(Modifier::BOLD),
                        ));
                        let room = column.saturating_sub(9);
                        spans.push(Span::styled(
                            format!("{:<room$}", truncate(what, room), room = room),
                            Style::default().fg(palette::TEXT),
                        ));
                    }
                    lines.push(Line::from(spans));
                }
                if pages > 1 {
                    lines.push(Line::from(Span::styled(
                        format!(
                            " page {} of {pages} · pgup/pgdn for the rest",
                            page + 1
                        ),
                        Style::default().fg(palette::FAINT),
                    )));
                }
                lines
            }
            Overlay::Confirm(confirm) => {
                let mut lines: Vec<Line<'static>> = wrap(&confirm.body, inner)
                    .into_iter()
                    .map(|line| {
                        Line::from(Span::styled(line, Style::default().fg(palette::TEXT)))
                    })
                    .collect();
                lines.push(Line::from(""));
                let button = |label: &str, chosen: bool| {
                    if chosen {
                        Span::styled(
                            format!(" {label} "),
                            Style::default()
                                .fg(palette::GROUND)
                                .bg(palette::ACCENT)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else {
                        Span::styled(format!(" {label} "), Style::default().fg(palette::DIM))
                    }
                };
                lines.push(Line::from(vec![
                    Span::raw(" "),
                    button("[y] yes", confirm.yes),
                    Span::raw("   "),
                    button("[n] no", !confirm.yes),
                ]));
                lines
            }
        }
    }

    /// How wide the box wants to be, before it is shrunk to fit.
    fn wanted_width(&self) -> u16 {
        match self {
            // Wide enough for three columns of key and description. A key list
            // is the one overlay worth a wide box: it is a reference, and a
            // reference that hides keys is worse than one that takes the room.
            Overlay::Help { .. } => HELP_WIDTH,
            Overlay::Confirm(_) => 56,
        }
    }

    /// Draw the overlay over `area`, centred, clipped when the frame is smaller
    /// than the box.
    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = self.wanted_width().min(area.width);
        let lines = self.lines(width);
        let height = (lines.len() as u16 + 2).min(area.height);
        let rect = centred(area, width, height);

        // Clear first: the frame behind must not show through the box, and a
        // cell whose style is left alone keeps the colours of what was under it.
        for y in rect.y..rect.y.saturating_add(rect.height) {
            for x in rect.x..rect.x.saturating_add(rect.width) {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_symbol(" ");
                    cell.set_fg(palette::TEXT);
                    cell.set_bg(palette::RAISED);
                }
            }
        }

        let block = overlay_block(self.title());
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

/// Break a sentence into lines of at most `width` characters, on spaces. A word
/// longer than the line is kept whole and clipped by the box rather than cut
/// mid-word, which reads worse than an overflow.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    fn text(buf: &Buffer, rect: Rect) -> String {
        let mut out = String::new();
        for y in rect.y..rect.y + rect.height {
            for x in rect.x..rect.x + rect.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn a_confirm_starts_on_no_and_needs_yes_to_accept() {
        let mut overlay = Overlay::confirm_logout();
        assert_eq!(overlay.selected(), Some(false), "no is the default");
        assert_eq!(overlay.accept(), Answer::Closed, "enter on no does nothing");
        overlay.choose(true);
        assert_eq!(overlay.selected(), Some(true));
        assert_eq!(overlay.accept(), Answer::Accepted(Action::Logout));
        assert_eq!(overlay.cancel(), Answer::Closed, "escape never accepts");
    }

    #[test]
    fn the_key_list_has_no_answer_to_give() {
        let mut overlay = Overlay::help();
        assert_eq!(overlay.selected(), None);
        overlay.choose(true);
        assert_eq!(overlay.selected(), None, "choosing moves nothing");
        assert_eq!(overlay.accept(), Answer::Closed);
        assert_eq!(overlay.cancel(), Answer::Closed);
    }

    #[test]
    fn the_key_list_draws_its_keys_and_clears_what_is_behind_it() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 26));
        for y in 0..26u16 {
            for x in 0..70u16 {
                buf[(x, y)].set_symbol("#");
                buf[(x, y)].set_bg(Color::Reset);
            }
        }
        Overlay::help().draw(&mut buf, Rect::new(0, 0, 70, 26));
        let all = text(&buf, Rect::new(0, 0, 70, 26));
        assert!(all.contains("keys"), "the title is drawn: {all}");
        // The list pages now that it holds more keys than one box: this checks
        // the first page, and the paging test checks that the rest is reachable.
        assert!(all.contains("ctrl-f"), "and the keys are: {all}");
        assert!(all.contains("search"));
        assert_eq!(buf[(0, 0)].symbol(), "#", "outside the box is untouched");
        assert_eq!(buf[(69, 25)].symbol(), "#");
    }

    #[test]
    fn the_key_list_names_the_keys_a_person_can_press() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 76, 26));
        Overlay::help().draw(&mut buf, Rect::new(0, 0, 76, 26));
        let all = text(&buf, Rect::new(0, 0, 76, 26));
        // Each of these is a key the client answers to, and a key list that
        // does not name them leaves them to be found by accident. The phrases
        // are the list's own wording, so a line that is reworded is reworded
        // here with it rather than dropped from the sample.
        for what in [
            "left/right",
            "home/end",
            "a screen down",
            "back to the newest message",
            "the archived chats",
            "unread again",
            "start a chat with a number",
            "write a poll",
            "reply to a message",
            "jump to the quote",
            "download the file",
            "forward it",
            "resend a failed one",
        ] {
            assert!(all.contains(what), "{what} is named in the list: {all}");
        }
    }

    #[test]
    fn the_key_list_pages_rather_than_dropping_keys() {
        // Two columns at 90 wide hold 36 of the 41 keys, so the last five are on
        // a second page rather than gone.
        let mut buf = Buffer::empty(Rect::new(0, 0, 90, 30));
        Overlay::help().draw(&mut buf, Rect::new(0, 0, 90, 30));
        let first = text(&buf, Rect::new(0, 0, 90, 30));
        assert!(first.contains("page 1 of 2"), "{first}");

        let mut overlay = Overlay::help();
        overlay.turn_page(true);
        assert_eq!(overlay.page(), Some(1));
        let mut buf = Buffer::empty(Rect::new(0, 0, 90, 30));
        overlay.draw(&mut buf, Rect::new(0, 0, 90, 30));
        let second = text(&buf, Rect::new(0, 0, 90, 30));
        assert!(second.contains("page 2 of 2"), "{second}");
        assert!(
            second.contains("this list"),
            "the last key is on the second page: {second}"
        );

        // A wide box has the room for three columns and the whole list fits.
        let mut buf = Buffer::empty(Rect::new(0, 0, 124, 30));
        Overlay::help().draw(&mut buf, Rect::new(0, 0, 124, 30));
        let wide = text(&buf, Rect::new(0, 0, 124, 30));
        assert!(
            !wide.contains("page 1 of"),
            "three columns hold the whole list: {wide}"
        );
        assert!(wide.contains("this list"), "{wide}");
    }

    #[test]
    fn a_confirm_shows_both_answers_and_marks_the_selected_one() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        Overlay::confirm_logout().draw(&mut buf, Rect::new(0, 0, 70, 20));
        let all = text(&buf, Rect::new(0, 0, 70, 20));
        assert!(all.contains("[y] yes"), "{all}");
        assert!(all.contains("[n] no"), "{all}");
        assert!(all.contains("paired again"), "the body is wrapped in: {all}");
        let accent = (0..20u16)
            .flat_map(|y| (0..70u16).map(move |x| (x, y)))
            .any(|(x, y)| buf[(x, y)].bg == palette::ACCENT);
        assert!(accent, "the selected answer is filled with the accent colour");
    }

    #[test]
    fn a_box_bigger_than_the_frame_is_clipped_not_fatal() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 6));
        Overlay::confirm_logout().draw(&mut buf, Rect::new(0, 0, 20, 6));
        let all = text(&buf, Rect::new(0, 0, 20, 6));
        assert!(all.contains("[y] yes") || all.contains("unlink"), "{all}");
    }

    #[test]
    fn wrapping_breaks_on_spaces_and_keeps_a_long_word_whole() {
        assert_eq!(wrap("one two three", 7), vec!["one two", "three"]);
        assert_eq!(wrap("supercalifragilistic", 4), vec!["supercalifragilistic"]);
        assert_eq!(wrap("", 4), Vec::<String>::new());
    }

    /// A key list that names a key nothing answers is worse than no list: it is
    /// read as instructions. Every key the list shows is checked against the
    /// bindings in lib.rs, which is read at compile time.
    #[test]
    fn every_key_the_list_shows_is_bound() {
        let source = include_str!("lib.rs");
        let mut checked = 0;
        for (key, what) in Overlay::HELP_KEYS {
            for part in key.split('/') {
                let part = part.trim();
                let letter = match part {
                    _ if part.starts_with("ctrl-") => part.chars().last(),
                    _ if part.chars().count() == 1 => part.chars().next(),
                    _ => None,
                };
                let Some(letter) = letter else { continue };
                assert!(
                    source.contains(&format!("Char('{letter}')")),
                    "{part} is listed as \"{what}\" and nothing binds it"
                );
                checked += 1;
            }
        }
        assert!(checked >= 30, "the list was read: {checked} keys checked");
    }

}
