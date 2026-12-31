//! The paper: the colour behind everything, asked of the terminal rather than painted.
//!
//! A cell with a background of its own is solid in every terminal there is, whatever the
//! window's opacity. The terminal's own background is the one thing that can be seen through,
//! so a look changes that instead (OSC 11) and leaves the cells alone. It is this tab's
//! background and nobody else's, and it is given back when joney leaves. This is janem's.

use std::io::Write;

use ratatui::style::Color;

use crate::theme::{Theme, Token};

/// ask for this theme's ink, paper and cursor
pub fn wear(theme: &Theme) -> String {
    let ask = |what: u8, color: Color| match color {
        Color::Rgb(r, g, b) => format!("\x1b]{what};rgb:{r:02x}/{g:02x}/{b:02x}\x1b\\"),
        _ => String::new(),
    };
    [ask(10, theme.color(Token::Text)), ask(11, theme.paper()), ask(12, theme.color(Token::Accent))].concat()
}

/// ask for whatever the terminal had before
pub const GIVE_BACK: &str = "\x1b]110\x1b\\\x1b]111\x1b\\\x1b]112\x1b\\";

/// whether the terminal is one known not to change its background when it is asked. there
/// the paper is painted, because dark ink on somebody's black window cannot be read
pub fn deaf(program: Option<&str>, term: Option<&str>) -> bool {
    program == Some("Apple_Terminal") || matches!(term, Some("linux" | "dumb"))
}

/// the same, for the terminal joney is in
pub fn deaf_here() -> bool {
    deaf(std::env::var("TERM_PROGRAM").ok().as_deref(), std::env::var("TERM").ok().as_deref())
}

/// write one of the above to the terminal
pub fn send(said: &str) {
    let mut out = std::io::stdout();
    let _ = out.write_all(said.as_bytes());
    let _ = out.flush();
}

/// whether a terminal has the octant characters the scenery is drawn in. they are new, and
/// one that does not know them shows an empty box for each
pub fn fine(windows_terminal: bool, program: &str, term: &str) -> bool {
    windows_terminal
        || matches!(program, "WezTerm" | "ghostty")
        || term.starts_with("foot")
        || term.contains("kitty")
        || term.contains("ghostty")
}

/// the same, asked of where this is running
pub fn fine_here() -> bool {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    fine(!var("WT_SESSION").is_empty(), &var("TERM_PROGRAM"), &var("TERM"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::looks::Look;

    #[test]
    fn a_look_asks_for_its_paper_and_nothing_is_left_changed_after() {
        let asked = wear(&Theme::of(Look::Marble));
        assert!(asked.contains("\x1b]11;rgb:fb/fa/f6\x1b\\"), "{asked:?}");
        for (what, back) in [("10", "110"), ("11", "111"), ("12", "112")] {
            assert!(asked.contains(&format!("\x1b]{what};")));
            assert!(GIVE_BACK.contains(&format!("\x1b]{back}\x1b\\")), "{what} is not given back");
        }
    }

    #[test]
    fn a_terminal_that_does_not_listen_is_known() {
        assert!(deaf(Some("Apple_Terminal"), None));
        assert!(deaf(None, Some("linux")));
        assert!(!deaf(None, None));
        assert!(!deaf(Some("ghostty"), Some("xterm-256color")));
    }
}
