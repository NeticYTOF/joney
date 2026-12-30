//!
//! Wrapping prose to a box's width.
//!
//! What used to be here was an overlay of its own - a help page and two confirms -
//! and nothing drew it and nothing answered it: the frame's dialogs live in
//! ui/over.rs, and every confirm the app asks is a popup. Deleting the dead half
//! left one function that three cards still call, so the module keeps its name and
//! loses everything else.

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

    #[test]
    fn wrapping_breaks_on_spaces_and_keeps_a_long_word_whole() {
        assert_eq!(wrap("one two three", 7), vec!["one two", "three"]);
        assert_eq!(wrap("supercalifragilistic", 4), vec!["supercalifragilistic"]);
        assert_eq!(wrap("", 4), Vec::<String>::new());
    }
}
