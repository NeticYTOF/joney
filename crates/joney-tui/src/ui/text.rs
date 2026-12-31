//! Measuring, cutting and wrapping words. Everything here counts cells rather than
//! letters, because a terminal does.

use unicode_width::UnicodeWidthChar;

/// how many cells a string takes on screen
pub(crate) fn cell_width(text: &str) -> usize {
    text.chars().map(|ch| ch.width().unwrap_or(0)).sum()
}

/// cut a string to a width in cells, between words, with an ellipsis where it was cut
pub(crate) fn fit(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if cell_width(text) <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let wide = ch.width().unwrap_or(0);
        if used + wide > width - 1 {
            break;
        }
        out.push(ch);
        used += wide;
    }
    // a cut goes between words when there is a gap close by. further back than that it throws
    // away more of the name than it tidies
    let next = text[out.len()..].chars().next();
    let breaks = |ch: char| ch.is_whitespace() || ch == '-' || ch == '_';
    if !next.is_some_and(char::is_whitespace)
        && let Some((at, ch)) = out.char_indices().rev().find(|(_, ch)| breaks(*ch))
        && cell_width(&out[at..]) <= if width > 40 { width / 3 } else { 4 }
    {
        out.truncate(at + if ch.is_whitespace() { 0 } else { ch.len_utf8() });
    }
    // a comma before the dots is the end of a thing nobody can see the rest of
    out.truncate(out.trim_end_matches(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | ':')).len());
    out.push('\u{2026}');
    out
}

/// the keys that fit in a width, whole ones only. the first is what the thing is for and `esc`
/// or `q` is the way out of it, so the others go first
pub(crate) fn fit_keys(hint: &str, between: &str, room: usize) -> String {
    let mut parts: Vec<&str> = hint.split(between).collect();
    while parts.len() > 1 && cell_width(&parts.join(between)) > room {
        let at = parts.iter().rposition(|part| !part.to_lowercase().starts_with("esc") && !part.starts_with("q ")).unwrap_or(parts.len() - 1);
        parts.remove(at);
    }
    fit(&parts.join(between), room)
}

/// wrap a paragraph to a width in cells
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for word in text.split_whitespace() {
        let word_width = cell_width(word);
        if used > 0 && used + 1 + word_width > width {
            lines.push(std::mem::take(&mut current));
            used = 0;
        }
        if used > 0 {
            current.push(' ');
            used += 1;
        }
        // one that is wider than a line of its own is broken where it has to be, or the end of
        // it would be past the edge where nobody can read it
        if word_width > width {
            for ch in word.chars() {
                let wide = ch.width().unwrap_or(0);
                if used > 0 && used + wide > width {
                    lines.push(std::mem::take(&mut current));
                    used = 0;
                }
                current.push(ch);
                used += wide;
            }
            continue;
        }
        current.push_str(word);
        used += word_width;
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn a_word_wider_than_the_line_goes_on_under_itself() {
        assert_eq!(wrap("see https://a.b/cdefgh now", 10), ["see", "https://a.", "b/cdefgh", "now"]);
        assert_eq!(wrap("日本語日本語", 5), ["日本", "語日", "本語"]);
        assert_eq!(wrap("a b", 1), ["a", "b"]);
        assert_eq!(wrap("日", 1), ["日"], "what cannot fit at all is still there");
    }
}
