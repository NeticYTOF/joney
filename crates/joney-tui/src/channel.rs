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
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::overlay::wrap;
use crate::themes::Skin;
use crate::ui::{card, truncate};

/// The card, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct ChannelCard {
    pub id: String,
    /// What the channel said about itself, once it has answered.
    pub info: Option<ChannelInfo>,
    /// Why it did not answer, when it did not.
    pub error: Option<String>,
    /// An action waiting for a second press. Following a channel changes the
    /// account, so one key must not do it.
    pub pending: Option<Pending>,
}

/// A channel action the card is about to take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    Follow,
    Unfollow,
    Mute,
    Unmute,
}

impl Pending {
    /// The key that asks for it, and what it does, in the card's own words.
    pub fn words(self) -> (&'static str, &'static str) {
        match self {
            Pending::Follow => ("f", "follow this channel"),
            Pending::Unfollow => ("u", "unfollow this channel"),
            Pending::Mute => ("m", "mute this channel"),
            Pending::Unmute => ("m", "unmute this channel"),
        }
    }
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
        self.pending = None;
    }

    /// Ask for an action. The first press only asks; the same press again
    /// answers yes, and a different one replaces the question rather than
    /// adding to it. Nothing is sent until this returns the action.
    pub fn ask(&mut self, pending: Pending) -> Option<Pending> {
        if self.pending == Some(pending) {
            self.pending = None;
            return Some(pending);
        }
        self.pending = Some(pending);
        None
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
                // Only when the server said: a mute state nobody reported is
                // not the same as "not muted".
                if info.muted == Some(true) {
                    line.push_str(", muted");
                }
                line
            }
            None => match &self.error {
                Some(_) => "couldn't read this channel".to_string(),
                None => "asking the server…".to_string(),
            },
        }
    }

    fn lines(&self, width: usize, rows: usize, s: &Skin) -> Vec<Line<'static>> {
        // the picture sits at the top left, so the words start after it
        let lead = usize::from(crate::avatar::CELLS_ACROSS) + 1;
        let beside = width.saturating_sub(lead);
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            format!(" {}", truncate(&self.summary(), beside)),
            Style::default().fg(s.dim.into()),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(s.line.into()),
        )));

        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {error}"),
                Style::default().fg(s.bad.into()),
            )));
            return out;
        }
        let Some(info) = &self.info else {
            out.push(Line::from(Span::styled(
                " asking the server…",
                Style::default().fg(s.faint.into()),
            )));
            return out;
        };

        let description = info.description.trim();
        if description.is_empty() {
            out.push(Line::from(Span::styled(
                " this channel does not describe itself",
                Style::default().fg(s.faint.into()),
            )));
        } else {
            // The card is only as tall as the frame allows, so the description
            // gets the rows left over after the lines that have to stay: the
            // summary, the rule, the two key lines, a question waiting for its
            // second press, and the invite code. A description that ran to the
            // bottom pushed the invite off the card, which hid the one thing on
            // it a person might want to copy. When the words do not all fit, the
            // last line they do fit on ends in an ellipsis rather than the text
            // stopping mid-sentence as if that were the end of it.
            let fixed = 2
                + 2
                + usize::from(self.pending.is_some())
                + usize::from(
                    info.invite
                        .as_deref()
                        .is_some_and(|code| !code.trim().is_empty()),
                );
            let budget = rows.saturating_sub(fixed).max(1);
            // the description starts in the picture's rows, so it is wrapped to
            // what is left beside it rather than under it
            let mut wrapped = wrap(description, beside.saturating_sub(1));
            let cut = wrapped.len() > budget;
            wrapped.truncate(budget);
            let last = wrapped.len().saturating_sub(1);
            for (n, line) in wrapped.iter().enumerate() {
                let words = if cut && n == last {
                    // `truncate` marks a line it had to cut itself, so the mark
                    // is added only when the line got here whole: two marks in a
                    // row read as a stutter rather than as "there is more".
                    let cut_line = truncate(line, beside.saturating_sub(2));
                    if cut_line.ends_with('…') {
                        cut_line
                    } else {
                        format!("{cut_line}…")
                    }
                } else {
                    line.clone()
                };
                out.push(Line::from(Span::styled(
                    format!(" {words}"),
                    Style::default().fg(s.text.into()),
                )));
            }
        }

        // The actions the card offers, said where they can be seen, and the
        // question when one is waiting for its second press.
        out.push(Line::from(Span::styled(
            " enter  load the last posts",
            Style::default().fg(s.dim.into()),
        )));
        // The mute key says what it will do to this channel, because a key that
        // sometimes mutes and sometimes unmutes has to name which.
        let mute = if self.info.as_ref().and_then(|info| info.muted) == Some(true) {
            "m unmute"
        } else {
            "m mute"
        };
        out.push(Line::from(Span::styled(
            format!(" f follow · u unfollow · {mute}"),
            Style::default().fg(s.dim.into()),
        )));
        if let Some(pending) = self.pending {
            let (key, what) = pending.words();
            out.push(Line::from(Span::styled(
                format!(" press {key} again to {what}"),
                Style::default().fg(s.bad.into()),
            )));
        }

        match info.invite.as_deref().filter(|code| !code.trim().is_empty()) {
            Some(code) => out.push(Line::from(Span::styled(
                format!(" invite {}", truncate(code, width.saturating_sub(9))),
                Style::default().fg(s.faint.into()),
            ))),
            // The server gives an invite code only when the channel has a link.
            // Saying nothing is better than showing an empty one.
            None => {}
        }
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

        let title = self
            .info
            .as_ref()
            .map(|info| info.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| crate::ui::bare_jid(&self.id));
        let inner = card(buf, rect, &title, s);
        Paragraph::new(lines).render(inner, buf);
    }
}


/// The channels this account follows, when the list is up. The cursor picks one
/// and opening it asks for that channel on its own: the list carries what the
/// server sent with it, which is not the description a card shows.
#[derive(Debug, Clone, Default)]
pub struct ChannelList {
    pub channels: Vec<ChannelInfo>,
    pub selected: usize,
    pub error: Option<String>,
    /// Whether the server has answered. An empty list before then is "asking",
    /// not "this account follows none".
    pub answered: bool,
    /// The name of a channel being created, while it is being typed.
    pub creating: Option<String>,
}

impl ChannelList {
    pub fn loading() -> ChannelList {
        ChannelList::default()
    }

    pub fn set_channels(&mut self, channels: Vec<ChannelInfo>) {
        self.selected = self.selected.min(channels.len().saturating_sub(1));
        self.channels = channels;
        self.answered = true;
        self.error = None;
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
        self.answered = true;
        self.channels.clear();
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.channels.len() {
            self.selected += 1;
        }
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn chosen(&self) -> Option<&ChannelInfo> {
        self.channels.get(self.selected)
    }

    /// Start naming a new channel. Nothing is created until the name is sent.
    pub fn start_creating(&mut self) {
        self.creating = Some(String::new());
    }

    pub fn type_name(&mut self, c: char) {
        if let Some(name) = &mut self.creating {
            name.push(c);
        }
    }

    pub fn backspace_name(&mut self) {
        if let Some(name) = &mut self.creating {
            name.pop();
        }
    }

    /// The name to create, if there is one worth sending.
    pub fn name_to_create(&self) -> Option<String> {
        self.creating
            .as_ref()
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
    }

    fn lines(&self, width: usize, rows: usize, s: &Skin) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {}", crate::overlay::wrap(error, width).join(" ")),
                Style::default().fg(s.bad.into()),
            )));
            return out;
        }
        if !self.answered {
            out.push(Line::from(Span::styled(
                " asking the server…",
                Style::default().fg(s.faint.into()),
            )));
            return out;
        }
        if let Some(name) = &self.creating {
            out.push(Line::from(Span::styled(
                format!(" new channel: {name}"),
                Style::default().fg(s.text.into()),
            )));
            out.push(Line::from(Span::styled(
                " enter create · esc cancel",
                Style::default().fg(s.dim.into()),
            )));
            return out;
        }
        if self.channels.is_empty() {
            out.push(Line::from(Span::styled(
                " this account follows no channels",
                Style::default().fg(s.faint.into()),
            )));
            out.push(Line::from(Span::styled(
                " n  start one",
                Style::default().fg(s.dim.into()),
            )));
            return out;
        }
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(s.line.into()),
        )));
        // The overlay is only as tall as the frame allows, so a list longer than
        // that has rows it cannot show. Without a window the cursor walked off
        // the bottom of the card: pressing down past the last visible row moved
        // the highlight onto a channel nobody could see, and enter opened it.
        // The window keeps the cursor in view, and the line under the list says
        // how many channels are not on it rather than letting it look complete.
        // The rule above the list and the key line under it are not the list.
        let space = rows.saturating_sub(2);
        let total = self.channels.len();
        let note = usize::from(total > space);
        let visible = space.saturating_sub(note).max(1);
        let start = if self.selected < visible {
            0
        } else {
            self.selected + 1 - visible
        };
        let end = (start + visible).min(total);
        for (index, channel) in self.channels.iter().enumerate().take(end).skip(start) {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(s.paper.into())
                    .bg(s.accent.into())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(s.text.into())
            };
            let name = if channel.name.trim().is_empty() {
                crate::ui::bare_jid(&channel.id)
            } else {
                channel.name.clone()
            };
            let mark = if channel.verified { "✓" } else { "" };
            let tail = ChannelCard::followers(channel.subscribers);
            let room = width.saturating_sub(tail.chars().count() + mark.chars().count() + 4);
            out.push(Line::from(vec![
                Span::styled(format!(" {} ", truncate(&name, room)), style),
                Span::styled(
                    format!("{mark} "),
                    if chosen {
                        style
                    } else {
                        Style::default().fg(s.dim.into())
                    },
                ),
                Span::styled(
                    format!("{tail} "),
                    if chosen {
                        style
                    } else {
                        Style::default().fg(s.faint.into())
                    },
                ),
            ]));
        }
        if note == 1 {
            let not_shown = total.saturating_sub(end - start);
            out.push(Line::from(Span::styled(
                format!(
                    " {}",
                    crate::ui::counted(not_shown, "more channel", "more channels")
                ),
                Style::default().fg(s.faint.into()),
            )));
        }
        // The list owns the keyboard while it is up, so it says what the keys do.
        out.push(Line::from(Span::styled(
            " \u{2191}\u{2193} choose \u{00b7} enter opens \u{00b7} n new \u{00b7} esc closes",
            Style::default().fg(s.dim.into()),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin) {
        self.draw_with(buf, area, s, None);
    }

    /// The same card with the channel's picture in its corner: the picture when
    /// the daemon has one, the initials when it does not, and never a hole.
    pub fn draw_with(
        &self,
        buf: &mut Buffer,
        area: Rect,
        s: &Skin,
        avatar: Option<&crate::avatar::Avatar>,
    ) {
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

        let inner = card(buf, rect, "channels", s);
        let title = self
            .info
            .as_ref()
            .map(|info| info.name.clone())
            .unwrap_or_else(|| crate::ui::bare_jid(&self.id));
        let lines = crate::avatar::beside(lines, usize::from(crate::avatar::CELLS_ACROSS) + 1);
        Paragraph::new(lines).render(inner, buf);
        // the picture goes on last, so nothing the card says can paint over it
        let tile = Rect {
            x: inner.x,
            y: inner.y,
            width: crate::avatar::CELLS_ACROSS,
            height: crate::avatar::CELLS_DOWN,
        };
        crate::avatar::draw_tile(buf, tile, &title, avatar, s);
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
            muted: None,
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
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let card = ChannelCard::loading("1203630@newsletter".into());
        assert_eq!(card.summary(), "asking the server…");
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(
            !drawn.contains("@newsletter"),
            "the title is not a wire address: {drawn}"
        );
        assert!(drawn.contains("asking the server"), "{drawn}");
    }

    #[test]
    fn an_answered_card_names_the_channel_and_its_followers() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        card.set_info(info());
        assert_eq!(card.summary(), "4200 followers, verified by WhatsApp");
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("Aarav's channel"), "the title: {drawn}");
        assert!(drawn.contains("4200 followers"), "{drawn}");
        assert!(drawn.contains("verified by WhatsApp"), "{drawn}");
        assert!(drawn.contains("notes on what I am building"), "{drawn}");
        assert!(drawn.contains("invite AABBCC"), "{drawn}");
        assert!(
            drawn.contains("load the last posts"),
            "the card says what enter does: {drawn}"
        );
    }

    #[test]
    fn a_muted_channel_says_so_and_the_mute_key_says_unmute() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        let mut muted = info();
        muted.muted = Some(true);
        card.set_info(muted);
        assert!(card.summary().contains("muted"));
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(drawn.contains("m unmute"), "{drawn}");
    }

    #[test]
    fn an_unknown_mute_state_claims_nothing() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        card.set_info(info());
        assert!(
            !card.summary().contains("muted"),
            "no state was reported, so none is claimed: {}",
            card.summary()
        );
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        assert!(text(&buf, 70, 24).contains("m mute"));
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
    fn a_follow_asks_once_and_only_the_second_press_says_yes() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        card.set_info(info());
        assert_eq!(card.ask(Pending::Follow), None, "the first press only asks");
        assert_eq!(card.pending, Some(Pending::Follow));
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(
            drawn.contains("press f again to follow this channel"),
            "the card asks before it acts: {drawn}"
        );
        assert_eq!(card.ask(Pending::Follow), Some(Pending::Follow));
        assert_eq!(card.pending, None, "the question is answered");
    }

    #[test]
    fn a_different_key_replaces_the_question_instead_of_adding_one() {
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        assert_eq!(card.ask(Pending::Follow), None);
        assert_eq!(card.ask(Pending::Mute), None, "mute is now the question");
        assert_eq!(card.pending, Some(Pending::Mute));
        assert_eq!(
            card.ask(Pending::Follow),
            None,
            "the follow that was never answered does not fire later"
        );
        assert_eq!(card.pending, Some(Pending::Follow));
    }

    /// The card sizes itself to its lines, and the frame is only sixteen rows
    /// tall at the smallest size. A channel that describes itself at the 512
    /// character limit must not push the card's own keys or its invite code off
    /// the bottom: a card that hides the keys it is offering is worse than one
    /// that shows less of the description.
    #[test]
    fn a_long_description_at_the_smallest_frame_keeps_the_keys_and_the_invite() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        let mut described = info();
        described.description = "line of what this channel is about. ".repeat(14);
        card.set_info(described);
        let mut buf = Buffer::empty(Rect::new(0, 0, 64, 16));
        card.draw(&mut buf, Rect::new(0, 0, 64, 16), s);
        let drawn = text(&buf, 64, 16);
        for row in drawn.lines() {
            println!("|{row}|");
        }
        assert!(
            drawn.contains("load the last posts"),
            "the keys are on screen: {drawn}"
        );
        assert!(drawn.contains("AABBCC"), "and the invite code: {drawn}");
        assert!(
            drawn.contains("…"),
            "and the description says it was cut: {drawn}"
        );
    }

    #[test]
    fn a_failure_is_a_sentence_not_an_empty_channel() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        card.set_error("that jid is not a channel".into());
        assert_eq!(card.summary(), "couldn't read this channel");
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("that jid is not a channel"), "{drawn}");
        assert!(!drawn.contains("followers"), "no count is invented: {drawn}");
    }

    #[test]
    fn a_channel_that_describes_nothing_says_so() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = ChannelCard::loading("1203630@newsletter".into());
        let mut bare = info();
        bare.description = "   ".into();
        bare.invite = None;
        bare.verified = false;
        bare.subscribers = 1;
        card.set_info(bare);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("does not describe itself"), "{drawn}");
        assert!(!drawn.contains("invite"), "no invite is drawn: {drawn}");
        assert_eq!(card.summary(), "1 follower");
    }
}

#[cfg(test)]
mod list_tests {
    use super::*;

    fn channel(id: &str, name: &str, subscribers: u64, verified: bool) -> ChannelInfo {
        ChannelInfo {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            subscribers,
            verified,
            invite: None,
            muted: None,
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
    fn a_list_that_has_not_answered_is_asking_not_empty() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let list = ChannelList::loading();
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        list.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("asking the server"), "{drawn}");
        assert!(!drawn.contains("follows no channels"), "{drawn}");
    }

    #[test]
    fn an_account_that_follows_none_is_told_so() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut list = ChannelList::loading();
        list.set_channels(Vec::new());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        list.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        assert!(text(&buf, 70, 20).contains("follows no channels"));
    }

    #[test]
    fn the_list_names_each_channel_and_what_the_cursor_is_on() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut list = ChannelList::loading();
        list.set_channels(vec![
            channel("1@newsletter", "one", 4200, true),
            channel("2@newsletter", "", 1, false),
        ]);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        list.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("one"), "{drawn}");
        assert!(drawn.contains("4200 followers"), "{drawn}");
        assert!(
            !drawn.contains("@newsletter"),
            "a channel with no name is shown by its id: {drawn}"
        );
        assert!(drawn.contains("1 follower"), "{drawn}");
        assert_eq!(list.chosen().map(|c| c.id.as_str()), Some("1@newsletter"));
        list.down();
        assert_eq!(list.chosen().map(|c| c.id.as_str()), Some("2@newsletter"));
        list.down();
        assert_eq!(list.chosen().map(|c| c.id.as_str()), Some("2@newsletter"));
        list.up();
        list.up();
        assert_eq!(list.chosen().map(|c| c.id.as_str()), Some("1@newsletter"));
    }

    #[test]
    fn a_new_channel_is_named_before_it_is_created() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut list = ChannelList::loading();
        list.set_channels(Vec::new());
        assert_eq!(list.name_to_create(), None);
        list.start_creating();
        assert_eq!(list.name_to_create(), None, "an empty name creates nothing");
        for c in "notes".chars() {
            list.type_name(c);
        }
        assert_eq!(list.name_to_create().as_deref(), Some("notes"));
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        list.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("new channel: notes"), "{drawn}");
        assert!(drawn.contains("enter create"), "{drawn}");
        list.backspace_name();
        assert_eq!(list.name_to_create().as_deref(), Some("note"));
    }

    #[test]
    fn a_failure_is_a_sentence_not_an_empty_list() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut list = ChannelList::loading();
        list.set_error("this store is not paired".into());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        list.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("this store is not paired"), "{drawn}");
        assert!(!drawn.contains("follows no channels"), "{drawn}");
        assert!(list.chosen().is_none());
    }

    /// The overlay is only as tall as the frame. With more channels than rows the
    /// cursor has to stay on screen, and the list has to say how many it is not
    /// showing instead of looking complete.
    #[test]
    fn a_long_list_keeps_the_cursor_in_view_and_counts_what_it_cannot_show() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut list = ChannelList::loading();
        let many: Vec<ChannelInfo> = (0..20)
            .map(|n| {
                channel(
                    &format!("{n}@newsletter"),
                    &format!("channel {n}"),
                    10 + n,
                    false,
                )
            })
            .collect();
        list.set_channels(many);
        for _ in 0..19 {
            list.down();
        }
        assert_eq!(list.chosen().map(|c| c.id.as_str()), Some("19@newsletter"));
        let mut buf = Buffer::empty(Rect::new(0, 0, 64, 16));
        list.draw(&mut buf, Rect::new(0, 0, 64, 16), s);
        let drawn = text(&buf, 64, 16);
        for row in drawn.lines() {
            println!("|{row}|");
        }
        assert!(
            drawn.contains("channel 19"),
            "the cursor is on screen: {drawn}"
        );
        assert!(
            drawn.contains("more channel"),
            "and the rest are counted: {drawn}"
        );
        assert!(
            !drawn.contains("channel 0 "),
            "the first channel has scrolled off: {drawn}"
        );
        assert!(
            drawn.contains("esc closes"),
            "and the list says how to leave it: {drawn}"
        );
    }
}
