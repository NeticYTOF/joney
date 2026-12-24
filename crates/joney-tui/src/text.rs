//! Measuring, cutting and wrapping, all in terminal cells and never in bytes.

use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// One thing a person would call a character, how it looks, and how wide it is.
pub type Glyph = (String, Style);

pub fn width(text: &str) -> usize {
    text.width()
}

/// Cut to a width, with an ellipsis when something was lost.
pub fn clip(text: &str, room: usize) -> String {
    if text.width() <= room {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 1;
    for g in text.graphemes(true) {
        used += g.width();
        if used > room {
            break;
        }
        out.push_str(g);
    }
    if room > 0 {
        out.truncate(out.trim_end().len());
        out.push('…');
    }
    out
}

/// Turn a message into glyphs, understanding WhatsApp's own marks: `*bold*`,
/// `_italic_`, `~struck~`, and links.
pub fn dress(text: &str, base: Style, link: Style) -> Vec<Glyph> {
    let mut out = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push(("\n".to_owned(), base));
        }
        let marks: Vec<&str> = line.graphemes(true).collect();
        let mut style = base;
        let mut open: Vec<(&str, usize)> = Vec::new();
        let mut at = 0;
        while at < marks.len() {
            let mark = marks[at];
            let fresh = at == 0 || !is_word(marks[at - 1]);
            if fresh && (starts(&marks[at..], "http://") || starts(&marks[at..], "https://") || starts(&marks[at..], "www.")) {
                while at < marks.len() && !marks[at].trim().is_empty() {
                    out.push((marks[at].to_owned(), link));
                    at += 1;
                }
                continue;
            }
            let modifier = match mark {
                "*" => Some(Modifier::BOLD),
                "_" => Some(Modifier::ITALIC),
                "~" => Some(Modifier::CROSSED_OUT),
                _ => None,
            };
            if let Some(modifier) = modifier {
                if open.last().is_some_and(|(m, end)| *m == mark && *end == at) {
                    open.pop();
                    style = style.remove_modifier(modifier);
                    at += 1;
                    continue;
                }
                if let Some(end) = partner(&marks, at, open.last().map_or(marks.len(), |o| o.1)) {
                    open.push((mark, end));
                    style = style.add_modifier(modifier);
                    at += 1;
                    continue;
                }
            }
            // a tab has no width of its own, and a control character has no business here
            if mark == "\t" {
                out.push((" ".to_owned(), style));
            } else if !mark.chars().any(char::is_control) {
                out.push((mark.to_owned(), style));
            }
            at += 1;
        }
    }
    out
}

fn is_word(mark: &str) -> bool {
    mark.chars().next().is_some_and(char::is_alphanumeric)
}

fn starts(marks: &[&str], with: &str) -> bool {
    with.chars().enumerate().all(|(i, c)| marks.get(i).is_some_and(|m| m.eq_ignore_ascii_case(c.encode_utf8(&mut [0; 4]))))
}

/// Where a mark that opens here is closed, if it is one that opens at all.
fn partner(marks: &[&str], at: usize, limit: usize) -> Option<usize> {
    if (at > 0 && is_word(marks[at - 1])) || marks.get(at + 1).is_none_or(|m| m.trim().is_empty() || *m == marks[at]) {
        return None;
    }
    (at + 2..limit).find(|end| {
        marks[*end] == marks[at] && !marks[end - 1].trim().is_empty() && marks.get(end + 1).is_none_or(|m| !is_word(m))
    })
}

/// Wrap glyphs between words, and inside a word only when it has a line to itself.
pub fn wrap(glyphs: &[Glyph], room: usize) -> Vec<Vec<Glyph>> {
    let room = room.max(2);
    let mut lines: Vec<Vec<Glyph>> = vec![Vec::new()];
    let mut used = 0;
    // the last space on this line, and the width up to and including it
    let mut gap: Option<(usize, usize)> = None;
    for glyph in glyphs {
        if glyph.0 == "\n" {
            lines.push(Vec::new());
            (used, gap) = (0, None);
            continue;
        }
        let wide = glyph.0.width();
        if used + wide > room {
            if glyph.0 == " " {
                lines.push(Vec::new());
                (used, gap) = (0, None);
                continue;
            }
            let line = lines.last_mut().expect("there is always a line");
            let carried = match gap {
                Some((at, _)) => line.split_off(at + 1),
                None => Vec::new(),
            };
            if gap.is_some() {
                line.pop();
            }
            used -= gap.map_or(used, |(_, upto)| upto);
            lines.push(carried);
            gap = None;
        }
        let line = lines.last_mut().expect("there is always a line");
        line.push(glyph.clone());
        used += wide;
        if glyph.0 == " " {
            gap = Some((line.len() - 1, used));
        }
    }
    lines
}

/// Glyphs back into as few spans as they need.
pub fn spans(glyphs: &[Glyph]) -> Vec<Span<'static>> {
    let mut out: Vec<Span<'static>> = Vec::new();
    for (g, style) in glyphs {
        match out.last_mut() {
            Some(last) if last.style == *style => last.content.to_mut().push_str(g),
            _ => out.push(Span::styled(g.clone(), *style)),
        }
    }
    out
}

/// The one or two letters that stand for somebody.
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric()));
    let first = words.next();
    let last = words.next_back();
    let out: String = [first, last].into_iter().flatten().flat_map(char::to_uppercase).collect();
    // letters that are two cells wide would not fit side by side
    match out.width() {
        0 => "?".into(),
        1 | 2 => out,
        _ => out.chars().next().map(String::from).unwrap_or_default(),
    }
}

/// A line of text being typed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Field {
    pub text: String,
    /// Where the cursor is, in bytes, always between two graphemes.
    pub at: usize,
}

impl Field {
    pub fn with(text: impl Into<String>) -> Field {
        let text = text.into();
        Field { at: text.len(), text }
    }

    pub fn put(&mut self, what: &str) {
        self.text.insert_str(self.at, what);
        self.at += what.len();
    }

    pub fn clear(&mut self) {
        *self = Field::default();
    }

    fn before(&self) -> usize {
        self.text[..self.at].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
    }

    pub fn left(&mut self) {
        self.at = self.before();
    }

    pub fn right(&mut self) {
        self.at += self.text[self.at..].graphemes(true).next().map_or(0, str::len);
    }

    pub fn home(&mut self) {
        self.at = self.text[..self.at].rfind('\n').map_or(0, |i| i + 1);
    }

    pub fn end(&mut self) {
        self.at += self.text[self.at..].find('\n').unwrap_or(self.text.len() - self.at);
    }

    pub fn backspace(&mut self) {
        let from = self.before();
        self.text.replace_range(from..self.at, "");
        self.at = from;
    }

    pub fn delete(&mut self) {
        let end = self.at + self.text[self.at..].graphemes(true).next().map_or(0, str::len);
        self.text.replace_range(self.at..end, "");
    }

    /// Back over the last word, the way ctrl+backspace does everywhere.
    pub fn rub_word(&mut self) {
        let head = self.text[..self.at].trim_end();
        let from = head.rfind(char::is_whitespace).map_or(0, |i| i + head[i..].chars().next().map_or(1, char::len_utf8));
        self.text.replace_range(from..self.at, "");
        self.at = from;
    }

    /// The rows it takes at a width, and which row and column the cursor is on.
    pub fn rows(&self, room: usize) -> (Vec<String>, (usize, usize)) {
        let room = room.max(2);
        let mut rows = vec![String::new()];
        let mut cursor = (0, 0);
        let mut used = 0;
        for (i, g) in self.text.grapheme_indices(true) {
            if i == self.at {
                cursor = (rows.len() - 1, used);
            }
            if g == "\n" {
                rows.push(String::new());
                used = 0;
                continue;
            }
            if used + g.width() > room {
                rows.push(String::new());
                used = 0;
                if i == self.at {
                    cursor = (rows.len() - 1, 0);
                }
            }
            rows.last_mut().expect("there is always a row").push_str(g);
            used += g.width();
        }
        if self.at == self.text.len() {
            if used >= room {
                rows.push(String::new());
                used = 0;
            }
            cursor = (rows.len() - 1, used);
        }
        (rows, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str, room: usize) -> Vec<String> {
        wrap(&dress(text, Style::default(), Style::default()), room)
            .into_iter()
            .map(|l| l.into_iter().map(|g| g.0).collect())
            .collect()
    }

    #[test]
    fn clipping_counts_cells() {
        assert_eq!(clip("hello", 10), "hello");
        assert_eq!(clip("hello world", 6), "hello…");
        assert_eq!(clip("日本語", 4), "日…");
        assert_eq!(clip("abc", 0), "");
    }

    #[test]
    fn words_wrap_whole_when_they_can() {
        assert_eq!(plain("the quick brown fox", 9), ["the quick", "brown fox"]);
        assert_eq!(plain("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(plain("one\n\ntwo", 9), ["one", "", "two"]);
        for line in plain("a mix of 日本語 and long-unbroken-words-in-it 👨‍👩‍👧 ok", 11) {
            assert!(width(&line) <= 11, "{line:?}");
        }
    }

    #[test]
    fn whatsapps_marks_are_understood_and_loose_ones_are_left() {
        let g = dress("so *very* good", Style::default(), Style::default());
        let bold: String = g.iter().filter(|g| g.1.add_modifier.contains(Modifier::BOLD)).map(|g| g.0.as_str()).collect();
        assert_eq!(bold, "very");
        assert_eq!(plain("2 * 3 * 4 and snake_case_name", 60), ["2 * 3 * 4 and snake_case_name"]);
        assert_eq!(plain("*open", 60), ["*open"]);
    }

    #[test]
    fn a_link_keeps_its_underscores() {
        let link = Style::default().add_modifier(Modifier::UNDERLINED);
        let g = dress("see https://a.b/x_y_z now", Style::default(), link);
        let linked: String = g.iter().filter(|g| g.1 == link).map(|g| g.0.as_str()).collect();
        assert_eq!(linked, "https://a.b/x_y_z");
    }

    #[test]
    fn a_field_moves_by_whole_characters() {
        let mut f = Field::with("hi 👨‍👩‍👧");
        f.backspace();
        assert_eq!(f.text, "hi ");
        f.home();
        f.put("oh ");
        assert_eq!((f.text.as_str(), f.at), ("oh hi ", 3));
        f.end();
        f.rub_word();
        assert_eq!(f.text, "oh ");
        assert_eq!(Field::with("abcd").rows(4).1, (1, 0));
    }

    #[test]
    fn everybody_has_initials() {
        assert_eq!(initials("Design crew"), "DC");
        assert_eq!(initials("rachael"), "R");
        assert_eq!(initials("+91 98765"), "99");
        assert_eq!(initials("🌿"), "?");
    }
}
