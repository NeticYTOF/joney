//! Glyphs. Every symbol the interface draws comes from here, so a terminal without
//! a patched font switches one struct instead of every widget.

/// one glyph set
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Icons {
    /// marker before the selected row
    pub selection: &'static str,
    /// a text channel
    pub text_channel: &'static str,
    /// a voice channel
    pub voice_channel: &'static str,
    /// a category header
    pub category: &'static str,
    /// a forum channel
    pub forum_channel: &'static str,
    /// an announcement channel
    pub announcement_channel: &'static str,
    /// a thread
    pub thread: &'static str,
    /// unread dot
    pub unread: &'static str,
    /// online
    pub online: &'static str,
    /// idle
    pub idle: &'static str,
    /// do not disturb
    pub dnd: &'static str,
    /// offline
    pub offline: &'static str,
    /// a bot tag
    pub bot: &'static str,
    /// a reply arrow
    pub reply: &'static str,
    /// an edited marker
    pub edited: &'static str,
    /// a locked channel
    pub locked: &'static str,
    /// a pinned message
    pub pinned: &'static str,
    /// an attachment
    pub attachment: &'static str,
    /// a failed send
    pub failed: &'static str,
    /// a pending send
    pub pending: &'static str,
    /// the typing indicator
    pub typing: &'static str,
}

impl Icons {
    /// the default set, needs a nerd font
    pub const fn nerd() -> Self {
        Self {
            selection: "\u{258c} ",
            text_channel: "#",
            voice_channel: "\u{266a}",
            category: "\u{25be}",
            forum_channel: "\u{2261}",
            announcement_channel: "\u{25b6}",
            thread: "\u{21b3}",
            unread: "\u{25cf}",
            online: "\u{25cf}",
            idle: "\u{25d0}",
            dnd: "\u{25a0}",
            offline: "\u{25cb}",
            bot: "BOT",
            reply: "\u{21b3}",
            edited: "edited",
            locked: "\u{25a3}",
            pinned: "\u{25c6}",
            attachment: "\u{25a4}",
            failed: "!",
            pending: "\u{2026}",
            typing: "\u{2026}",
        }
    }

    /// plain unicode, works in any terminal
    pub const fn unicode() -> Self {
        Self {
            selection: "> ",
            text_channel: "#",
            voice_channel: "~",
            category: "v",
            forum_channel: "=",
            announcement_channel: "!",
            thread: ">",
            unread: "*",
            online: "o",
            idle: "-",
            dnd: "x",
            offline: ".",
            bot: "BOT",
            reply: "->",
            edited: "edited",
            locked: "L",
            pinned: "*",
            attachment: "+",
            failed: "!",
            pending: "~",
            typing: "...",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sets_have_a_selection_marker() {
        assert!(!Icons::nerd().selection.is_empty());
        assert!(!Icons::unicode().selection.is_empty());
    }
}
