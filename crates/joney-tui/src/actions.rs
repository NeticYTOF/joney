//! The message-actions menu.
//!
//! One key puts what a person does to a message in one place, so nothing has to
//! be remembered: reply, star, forward, copy, info. The menu knows what the
//! message is, so the star row says which way it will go.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette, truncate};

/// What can be done to the message under the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Retry,
    Reply,
    Star,
    Forward,
    Copy,
    Info,
    React,
    Download,
    Vote,
    Played,
    Jump,
    Edit,
    Delete,
    Revoke,
}

impl Action {
    /// Every action, in the order the menu lists them.
    pub const ALL: [Action; 14] = [
        Action::Retry,
        Action::Reply,
        Action::Star,
        Action::Forward,
        Action::Copy,
        Action::Info,
        Action::React,
        Action::Download,
        Action::Vote,
        Action::Played,
        Action::Jump,
        Action::Edit,
        Action::Delete,
        Action::Revoke,
    ];

    /// The key that chooses it, both from the menu and from the thread.
    pub fn key(self) -> char {
        match self {
            Action::Retry => 'y',
            Action::Reply => 'r',
            Action::Star => 's',
            Action::Forward => 'f',
            Action::Copy => 'c',
            Action::Info => 'i',
            Action::React => '+',
            Action::Download => 'o',
            Action::Vote => 'v',
            Action::Played => 'p',
            Action::Jump => 'j',
            Action::Edit => 'e',
            Action::Delete => 'd',
            Action::Revoke => 'x',
        }
    }

    /// The line the menu draws. The star says which way it will go, because the
    /// menu knows what the message is now.
    pub fn label(self, starred: bool) -> String {
        match self {
            Action::Retry => String::from("send it again"),
            Action::Reply => String::from("reply"),
            Action::Star if starred => String::from("remove the star"),
            Action::Star => String::from("star"),
            Action::Forward => String::from("forward"),
            Action::Copy => String::from("copy the text"),
            Action::Info => String::from("info"),
            Action::React => String::from("react"),
            Action::Download => String::from("download the file"),
            Action::Vote => String::from("vote on the poll"),
            Action::Played => String::from("say the voice note was played"),
            Action::Jump => String::from("jump to the message it replies to"),
            Action::Edit => String::from("edit the text"),
            Action::Delete => String::from("delete from this device"),
            Action::Revoke => String::from("delete for everyone"),
        }
    }

    /// Whether choosing it needs a second press. Deleting a message is the one
    /// thing here that cannot be undone by doing it again.
    pub fn asks_first(self) -> bool {
        matches!(self, Action::Delete | Action::Revoke)
    }

    /// Whether it only makes sense for a message this account sent: nobody can
    /// edit or take back somebody else's message.
    pub fn mine_only(self) -> bool {
        matches!(self, Action::Edit | Action::Revoke)
    }

    /// Whether it only makes sense for a message that quotes another one.
    pub fn quoted_only(self) -> bool {
        matches!(self, Action::Jump)
    }

    /// Whether it only makes sense for a message with a file that is not on
    /// this device yet.
    pub fn remote_only(self) -> bool {
        matches!(self, Action::Download)
    }

    /// Whether it only makes sense for a message this account sent that failed.
    /// Those are the only ones with something to send again.
    pub fn failed_only(self) -> bool {
        matches!(self, Action::Retry)
    }

    /// Whether it only makes sense for a poll.
    pub fn poll_only(self) -> bool {
        matches!(self, Action::Vote)
    }

    /// Whether it has to name the message to WhatsApp, or look it up again on
    /// this side. A message the bridge confirmed without an id can still be read
    /// and copied, and nothing else: forwarding looks the row up by its id in the
    /// daemon's store, and two messages with no id cannot be told apart, so the
    /// row is not offered rather than forwarding the wrong one.
    pub fn needs_id(self) -> bool {
        !matches!(self, Action::Copy)
    }

    /// Whether it only makes sense for somebody else's voice note. A terminal
    /// cannot play one, so the person who listened is the one who says so.
    pub fn voice_only(self) -> bool {
        matches!(self, Action::Played)
    }

    /// The action a letter stands for, if it stands for one.
    pub fn from_key(c: char) -> Option<Action> {
        Action::ALL.into_iter().find(|action| action.key() == c)
    }
}

/// The mark on an id that names a row on this device and nothing on the wire.
/// A send the bridge confirmed without an id is kept under one of these, so two
/// such messages do not merge into one row in a store that keys by id.
pub const LOCAL_ID_PREFIX: &str = "local:";

/// Whether an id is one WhatsApp can be told about. Everything that would have to
/// name the message on the wire asks this, so a locally-named row is treated the
/// same as one with no id at all.
pub fn names_a_wire_id(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty() && !id.starts_with(LOCAL_ID_PREFIX)
}

/// What the copy row would put on the clipboard. A photo has no text to
/// copy, but the file it was saved as has a path, and that path is the thing a
/// person can paste somewhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CopyTarget {
    Text,
    Path,
    /// Nothing on this message can be copied, so the row is not offered.
    #[default]
    Nothing,
}

/// The menu, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct ActionsMenu {
    /// The message every action is about.
    pub message_id: String,
    /// What it says, one line, so the menu says what it is acting on.
    pub preview: String,
    /// Whether it is starred now, which the star row reads.
    pub starred: bool,
    /// Which row is chosen.
    pub selected: usize,
    /// Whether the chosen row has been asked for once and is waiting for the
    /// second press.
    pub confirm: bool,
    /// Whether the message is this account's own. Only its own messages can be
    /// edited, so the row is not offered for anyone else's.
    pub mine: bool,
    /// Whether the message replies to another one, which is the only case a
    /// jump has somewhere to go.
    pub quoted: bool,
    /// What copy would take, so the row says which it will be.
    pub copy: CopyTarget,
    /// Whether the message carries a file that is not here yet.
    pub remote: bool,
    /// Whether the message is a poll, which is the only thing a vote goes on.
    pub poll: bool,
    /// Whether the message is somebody else's voice note, the only thing a
    /// played receipt means anything for.
    pub voice: bool,
    /// Whether the message is this account's own and failed, which is the only
    /// case where its words can go again.
    pub failed: bool,
}

impl ActionsMenu {
    pub fn new(message_id: String, preview: String, starred: bool) -> ActionsMenu {
        ActionsMenu {
            message_id,
            preview,
            starred,
            selected: 0,
            confirm: false,
            mine: false,
            quoted: false,
            copy: CopyTarget::Text,
            remote: false,
            poll: false,
            voice: false,
            failed: false,
        }
    }

    /// The rows this message can be offered: its own text can be edited, and
    /// nothing else can.
    pub fn rows(&self) -> Vec<Action> {
        Action::ALL
            .into_iter()
            .filter(|action| !action.mine_only() || self.mine)
            .filter(|action| !action.quoted_only() || self.quoted)
            .filter(|action| !action.remote_only() || self.remote)
            .filter(|action| !action.poll_only() || self.poll)
            .filter(|action| !action.voice_only() || self.voice)
            .filter(|action| !action.failed_only() || self.failed)
            .filter(|action| *action != Action::Copy || self.copy != CopyTarget::Nothing)
            .filter(|action| !action.needs_id() || names_a_wire_id(&self.message_id))
            .collect()
    }

    /// The line for one row. Copy is the one row whose wording depends on the
    /// message, which only the menu knows.
    fn row_label(&self, action: Action) -> String {
        match action {
            Action::Copy if self.copy == CopyTarget::Path => String::from("copy the file's path"),
            other => other.label(self.starred),
        }
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.rows().len() {
            self.selected += 1;
        }
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// The action the cursor is on.
    pub fn chosen(&self) -> Action {
        let rows = self.rows();
        rows[self.selected.min(rows.len() - 1)]
    }

    fn lines(&self, width: usize, rows: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            format!(
                " “{}”",
                truncate(&self.preview.replace('\n', " "), width.saturating_sub(4))
            ),
            Style::default().fg(palette::DIM),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(palette::LINE),
        )));
        if self.message_id.trim().is_empty() {
            out.push(Line::from(Span::styled(
                " this message went out with no id, so only forward and copy are here",
                Style::default().fg(palette::DIM),
            )));
        }
        if self.confirm {
            out.push(Line::from(Span::styled(
                format!(
                    " press {} again to {}",
                    self.chosen().key(),
                    self.row_label(self.chosen())
                ),
                Style::default().fg(palette::DANGER),
            )));
        }
        // The card is only as tall as the frame allows and one message can offer
        // twelve actions, so the rows are a window that follows the cursor. Every
        // row used to be drawn from the top: on a 64x16 frame the cursor walked
        // below the bottom of the card, and the line that says how to leave was
        // clipped off it.
        let all = self.rows();
        let total = all.len();
        let fixed = 3
            + usize::from(self.confirm)
            + usize::from(self.message_id.trim().is_empty());
        let note = usize::from(total > rows.saturating_sub(fixed));
        let visible = rows.saturating_sub(fixed + note).max(1);
        let start = if self.selected < visible {
            0
        } else {
            self.selected + 1 - visible
        };
        let end = (start + visible).min(total);
        for (index, action) in all.iter().enumerate().take(end).skip(start) {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(palette::GROUND)
                    .bg(palette::ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette::TEXT)
            };
            out.push(Line::from(vec![
                Span::styled(format!(" {}", action.key()), style),
                Span::styled(
                    format!(
                        "  {}",
                        truncate(&self.row_label(*action), width.saturating_sub(4))
                    ),
                    style,
                ),
            ]));
        }
        if note == 1 {
            let not_shown = total.saturating_sub(end - start);
            out.push(Line::from(Span::styled(
                format!(
                    " {}",
                    crate::ui::counted(not_shown, "more action", "more actions")
                ),
                Style::default().fg(palette::FAINT),
            )));
        }
        // Every row names its own key, and the two that work every row - moving
        // and leaving - are said here, because a menu that takes the keyboard and
        // does not say how to get out of it is a menu a person gets stuck in.
        out.push(Line::from(Span::styled(
            " \u{2191}\u{2193} choose \u{00b7} enter does it \u{00b7} esc closes",
            Style::default().fg(palette::ACCENT_DIM),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 44.min(area.width);
        let rows = area.height.saturating_sub(2) as usize;
        let lines = self.lines(width.saturating_sub(2) as usize, rows);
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

        let block = overlay_block("message");
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

/// The OSC 52 sequence that hands text to the terminal's own clipboard. It is
/// the only clipboard a program that does not own the display can reach, and
/// the text never leaves this machine.
pub fn clipboard_sequence(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes()))
}

/// Base64, because OSC 52 carries the text that way and this crate has no
/// encoder of its own.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message the bridge confirmed without an id can be read and copied, and
    /// that is all: every other row would have to name it, and two messages with
    /// no id cannot be told apart - forwarding one would be a guess about which.
    /// The menu takes the keyboard and every row names its own key, but nothing
    /// said how to move between the rows or leave without choosing one.
    #[test]
    fn the_menu_says_how_to_move_and_how_to_leave() {
        let mut menu = ActionsMenu::new("3EB0A1B2C3".into(), "the invoice is late".into(), false);
        menu.mine = true;
        menu.quoted = true;
        menu.remote = true;
        menu.poll = true;
        menu.voice = true;
        // Twelve actions, more than a 64x16 card holds: the cursor walks to the
        // last one, which has to stay on the card with the keys under it.
        for _ in 0..11 {
            menu.down();
        }
        let all = drawn(&menu, 64, 16);
        for row in all.lines() {
            println!("|{row}|");
        }
        assert!(all.contains("esc closes"), "the way out: {all}");
        assert!(all.contains("enter does it"), "and what enter does: {all}");
        assert!(
            all.contains("delete from this device"),
            "and the row the cursor is on: {all}"
        );
        assert!(all.contains("more action"), "and what is not on the card: {all}");

        // A tall frame fits every row, so the window must not have scrolled.
        let tall = drawn(&menu, 64, 40);
        assert!(tall.contains("reply"), "the first row is on screen: {tall}");
        assert!(
            !tall.contains("more action"),
            "and nothing is counted as hidden when it is not: {tall}"
        );
    }

    #[test]
    fn a_message_without_an_id_is_only_offered_copy() {
        let mut menu = ActionsMenu::new(String::new(), "went out unnamed".into(), false);
        menu.mine = true;
        menu.quoted = true;
        menu.remote = true;
        menu.poll = true;
        menu.voice = true;
        assert_eq!(menu.rows(), vec![Action::Copy]);

        // The same for a row kept under a local id, which is how a send with no
        // id is stored so that two of them do not become one.
        let local = ActionsMenu::new(
            format!("{}client-1", LOCAL_ID_PREFIX),
            "went out unnamed".into(),
            false,
        );
        assert_eq!(local.rows(), vec![Action::Copy]);
        assert!(!names_a_wire_id(&format!("{}client-1", LOCAL_ID_PREFIX)));
        assert!(names_a_wire_id("3EB0A1B2C3"));
        assert!(Action::Reply.needs_id(), "a quote names the message it quotes");
        assert!(
            Action::Forward.needs_id(),
            "forwarding looks the message up by id, and an empty id is not a lookup"
        );
        assert!(!Action::Copy.needs_id());
    }

    /// And the menu says why the rest are missing, so a person is not left
    /// wondering where edit went.
    #[test]
    fn the_menu_says_when_a_message_has_no_id() {
        let menu = ActionsMenu::new(String::new(), "went out unnamed".into(), false);
        let screen = drawn(&menu, 46, 12);
        assert!(
            screen.contains("no id"),
            "the menu should say why rows are missing: {screen}"
        );
    }

    #[test]
    fn the_menu_offers_sending_again_only_for_a_failed_message() {
        let mut menu = ActionsMenu::new("m1".into(), "hello".into(), false);
        assert!(
            !menu.rows().contains(&Action::Retry),
            "a message that went has nothing to send again"
        );
        menu.failed = true;
        assert!(menu.rows().contains(&Action::Retry), "a failed one does");
        assert_eq!(Action::Retry.key(), 'y');
        assert_eq!(Action::Retry.label(false), "send it again");
    }

    fn drawn(menu: &ActionsMenu, width: u16, height: u16) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        menu.draw(&mut buf, Rect::new(0, 0, width, height));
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
    fn every_action_is_on_the_menu_with_its_key() {
        let menu = ActionsMenu::new("m1".into(), "the thing I said".into(), false);
        let drawn = drawn(&menu, 60, 20);
        for (key, label) in [
            ('r', "reply"),
            ('s', "star"),
            ('f', "forward"),
            ('c', "copy the text"),
            ('i', "info"),
            ('d', "delete from this device"),
        ] {
            assert!(drawn.contains(&format!("{key}  {label}")), "{key}: {drawn}");
        }
        assert!(
            drawn.contains("the thing I said"),
            "the message is named: {drawn}"
        );
    }

    #[test]
    fn a_starred_message_offers_to_remove_the_star() {
        let menu = ActionsMenu::new("m1".into(), "hello".into(), true);
        let drawn = drawn(&menu, 60, 20);
        assert!(drawn.contains("remove the star"), "{drawn}");
    }

    #[test]
    fn the_cursor_moves_and_stops_at_the_ends() {
        let mut menu = ActionsMenu::new("m1".into(), "hello".into(), false);
        assert_eq!(menu.chosen(), Action::Reply);
        menu.up();
        assert_eq!(menu.chosen(), Action::Reply, "nothing above the first row");
        for _ in 0..10 {
            menu.down();
        }
        assert_eq!(menu.chosen(), Action::Delete, "the last row is the last");
        assert_eq!(
            menu.rows().len(),
            7,
            "reacting is offered on anyone's message; editing and taking one back are not"
        );
    }

    #[test]
    fn the_menu_says_when_a_row_is_waiting_for_the_second_press() {
        let mut menu = ActionsMenu::new("m1".into(), "hello".into(), false);
        menu.selected = menu
            .rows()
            .iter()
            .position(|action| *action == Action::Delete)
            .expect("delete is on the menu");
        menu.confirm = true;
        let drawn = drawn(&menu, 60, 20);
        assert!(
            drawn.contains("press d again to delete from this device"),
            "the question names what the second press does: {drawn}"
        );
    }

    #[test]
    fn the_two_deletes_ask_first() {
        assert!(Action::Delete.asks_first());
        assert!(Action::Revoke.asks_first(), "taking it back from everyone too");
        for action in Action::ALL {
            if action != Action::Delete && action != Action::Revoke {
                assert!(!action.asks_first(), "{action:?} should not ask");
            }
        }
    }

    #[test]
    fn a_message_of_your_own_offers_an_edit_and_someone_elses_does_not() {
        let mut menu = ActionsMenu::new("m1".into(), "hello".into(), false);
        menu.mine = true;
        let mine = drawn(&menu, 60, 20);
        assert!(mine.contains("e  edit the text"), "{mine}");
        assert!(mine.contains("x  delete for everyone"), "{mine}");
        assert_eq!(menu.rows().len(), 9);

        menu.mine = false;
        let theirs = drawn(&menu, 60, 20);
        assert!(
            !theirs.contains("edit the text"),
            "nobody can edit someone else's message: {theirs}"
        );
        assert!(
            !theirs.contains("delete for everyone"),
            "and nobody can take one back either: {theirs}"
        );
    }

    #[test]
    fn anyone_can_react_and_every_action_has_its_own_key() {
        // A reaction is the one action that is not about the message being
        // yours: it goes on anyone's.
        assert!(!Action::React.mine_only());
        let mut seen = Vec::new();
        for action in Action::ALL {
            assert!(!seen.contains(&action.key()), "two actions share a key");
            seen.push(action.key());
            assert_eq!(Action::from_key(action.key()), Some(action));
        }
        assert_eq!(Action::React.key(), '+');
    }

    #[test]
    fn a_vote_is_only_offered_on_a_poll() {
        let mut menu = ActionsMenu::new("m1".into(), "hello".into(), false);
        assert!(
            !drawn(&menu, 60, 20).contains("vote on the poll"),
            "only a poll can be voted on"
        );
        menu.poll = true;
        let drawn = drawn(&menu, 60, 20);
        assert!(drawn.contains("v  vote on the poll"), "{drawn}");
    }

    #[test]
    fn a_download_is_only_offered_while_the_file_is_not_here() {
        let mut menu = ActionsMenu::new("m1".into(), "hello".into(), false);
        assert!(
            !drawn(&menu, 60, 20).contains("download the file"),
            "a message with no file has nothing to fetch"
        );
        menu.remote = true;
        let drawn = drawn(&menu, 60, 20);
        assert!(drawn.contains("o  download the file"), "{drawn}");
    }

    #[test]
    fn the_copy_row_says_what_it_would_copy_and_is_hidden_when_there_is_nothing() {
        let mut menu = ActionsMenu::new("m1".into(), "hello".into(), false);
        assert!(drawn(&menu, 60, 20).contains("c  copy the text"));

        menu.copy = CopyTarget::Path;
        let path_row = drawn(&menu, 60, 20);
        assert!(path_row.contains("c  copy the file's path"), "{path_row}");

        menu.copy = CopyTarget::Nothing;
        let nothing = drawn(&menu, 60, 20);
        assert!(
            !nothing.contains("copy"),
            "a message with neither text nor a file offers no copy: {nothing}"
        );
    }

    #[test]
    fn a_jump_is_only_offered_on_a_message_that_replies_to_one() {
        let mut menu = ActionsMenu::new("m1".into(), "hello".into(), false);
        assert!(
            !drawn(&menu, 60, 20).contains("jump to the message it replies to"),
            "a message that replies to nothing has nowhere to jump"
        );
        menu.quoted = true;
        let drawn = drawn(&menu, 60, 20);
        assert!(drawn.contains("j  jump to the message it replies to"), "{drawn}");
    }

    #[test]
    fn a_letter_stands_for_its_action_and_nothing_else_does() {
        assert_eq!(Action::from_key('r'), Some(Action::Reply));
        assert_eq!(Action::from_key('c'), Some(Action::Copy));
        assert_eq!(Action::from_key('z'), None);
    }

    #[test]
    fn the_clipboard_sequence_carries_the_text_encoded() {
        assert_eq!(
            clipboard_sequence("hello"),
            "\u{1b}]52;c;aGVsbG8=\u{7}",
            "OSC 52 with the text in base64"
        );
        assert_eq!(clipboard_sequence(""), "\u{1b}]52;c;\u{7}");
        // Two bytes pad with one '=' and one with two.
        assert_eq!(base64(b"hi"), "aGk=");
        assert_eq!(base64(b"h"), "aA==");
    }
}
