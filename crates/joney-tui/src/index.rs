//! The line index: message → its first line, and how many lines it takes.
//!
//! The thread used to wrap every message in the window on every frame and then
//! throw away the part above the fold. That is the shape the spec forbids
//! (ui-spec 9.1): the work is proportional to the chat, not to the screen, and
//! scrolling has no honest unit to move in.
//!
//! Here each message is measured once per width, with ratatui's own wrapper, so
//! the number agrees with what the paragraph will draw. Heights are cached by
//! message id, so a page of older messages arriving at the top costs one
//! measurement per new message and nothing else. The index holds numbers, never
//! text: the lines themselves are built only for the messages the viewport
//! actually touches.

use std::collections::HashMap;

use joney_protocol::Message;
use ratatui::text::Line;

use crate::ui::message_lines;

/// One measured chat window.
pub struct LineIndex {
    /// The width the heights were measured at. A different width invalidates
    /// every measurement, because wrapping is what the number means.
    width: u16,
    /// Visual lines per message id at this width.
    heights: HashMap<String, usize>,
    /// The ids in order, and the first line each one starts on.
    ids: Vec<String>,
    /// A stamp of everything `measure` reads, parallel to `ids`. A message
    /// changed in place keeps its id: an edit rewrites its words, a poll's
    /// options arrive, a reaction lands. The ids alone cannot say whether a
    /// cached height is still right; the stamp can.
    stamps: Vec<u64>,
    firsts: Vec<usize>,
    /// Where each message's own lines begin, under any day separator above it.
    bodies: Vec<usize>,
    /// Whether the store has more history above the oldest message on screen.
    /// The line that says so is the first line of the thread, counted here like
    /// a day separator, so it comes into view exactly when the reader reaches the
    /// top of what is loaded.
    more_above: bool,
    /// What that line says. A channel's history is posts, and calling them
    /// messages on screen is the client telling the reader about the wrong thing.
    more_above_line: &'static str,
    total: usize,
    /// The message the unread run starts at, as the caller named it.
    unread_from: Option<String>,
    /// The line the unread divider sits on, when the window has one. It takes a
    /// line of its own, so every message below it starts one line lower than it
    /// otherwise would: the index and the drawing have to agree about that or
    /// the whole thread draws a row off.
    divider: Option<usize>,
}

impl Default for LineIndex {
    fn default() -> Self {
        LineIndex {
            width: 0,
            heights: HashMap::new(),
            ids: Vec::new(),
            stamps: Vec::new(),
            firsts: Vec::new(),
            bodies: Vec::new(),
            more_above: false,
            more_above_line: "  older messages above · pgup",
            total: 0,
            unread_from: None,
            divider: None,
        }
    }
}

impl LineIndex {
    /// Bring the index up to date with the window. Cheap when nothing changed,
    /// which is the common case: most frames draw the same messages again.
    pub fn sync(
        &mut self,
        messages: &[Message],
        width: u16,
        names: bool,
        unread_from: Option<&str>,
    ) {
        let divider = unread_from.and_then(|id| {
            messages
                .iter()
                .position(|message| message.id == id)
        });
        if width != self.width {
            self.width = width;
            self.heights.clear();
            self.ids.clear();
        }
        let stamps: Vec<u64> = messages.iter().map(measure_stamp).collect();
        let same_ids = self.ids.len() == messages.len()
            && self
                .ids
                .iter()
                .zip(messages)
                .all(|(id, message)| id == &message.id);
        if same_ids
            && self.stamps == stamps
            && self.unread_from.as_deref() == unread_from
        {
            return;
        }
        // The window is the same messages but one of them changed in place: its
        // words, its poll, its reactions. A height that belonged to the old
        // content draws the thread a row off, so those are measured again.
        if same_ids {
            for (index, message) in messages.iter().enumerate() {
                if self.stamps.get(index) != Some(&stamps[index]) {
                    self.heights.remove(&message.id);
                }
            }
        }

        self.ids.clear();
        self.stamps = stamps;
        self.firsts.clear();
        self.bodies.clear();
        // The note above the oldest message is line 0 when there is more history
        // to ask for, so every other line sits one below it.
        self.total = usize::from(self.more_above && !messages.is_empty());
        self.divider = None;
        self.unread_from = unread_from.map(str::to_string);
        // A message that starts a new day carries a separator line above it. The
        // height that is cached is the message's own: whether it needs the line
        // depends on the message before it, which changes as pages arrive, so the
        // line is counted here and not in the cache.
        let mut previous_day: Option<i64> = None;
        for (at, message) in messages.iter().enumerate() {
            let own = match self.heights.get(&message.id) {
                Some(height) => *height,
                None => {
                    let height = measure(message, width, named(at, messages, names));
                    self.heights.insert(message.id.clone(), height);
                    height
                }
            };
            let day = day_of(message.ts);
            let separator = usize::from(previous_day != Some(day));
            previous_day = Some(day);
            self.firsts.push(self.total);
            // The message's own lines start under its day separator. The picture
            // is drawn from this row, so it cannot paint over the line above it.
            self.bodies.push(self.total + separator);
            self.total += own + separator;
            self.ids.push(message.id.clone());
        }
        // The divider is a line of its own above the first unread message, so
        // that message and everything after it start one line lower.
        if let Some(position) = divider {
            let at = self.firsts[position];
            for first in self.firsts.iter_mut().skip(position) {
                *first += 1;
            }
            for body in self.bodies.iter_mut().skip(position) {
                *body += 1;
            }
            self.total += 1;
            self.divider = Some(at);
        }
        // Keep the cache from growing without bound as pages come and go.
        if self.heights.len() > messages.len() * 2 + 64 {
            let live: std::collections::HashSet<&String> = self.ids.iter().collect();
            self.heights.retain(|id, _| live.contains(id));
        }
    }

    /// Forget everything. Called when the open chat changes.
    pub fn clear(&mut self) {
        self.heights.clear();
        self.ids.clear();
        self.stamps.clear();
        self.firsts.clear();
        self.bodies.clear();
        self.total = 0;
    }

    /// The whole window's height in lines.
    pub fn total(&self) -> usize {
        self.total
    }

    /// How many lines a message takes, if it has been measured.
    pub fn height_of(&self, id: &str) -> Option<usize> {
        self.heights.get(id).copied()
    }

    /// The line a message starts on, if it is in the window.
    pub fn first_line_of(&self, id: &str) -> Option<usize> {
        self.ids
            .iter()
            .position(|known| known == id)
            .map(|index| self.firsts[index])
    }

    /// The message whose lines contain `line`. Used to anchor a scrolled view so
    /// that a message arriving at the bottom does not move what is being read.
    pub fn id_at_line(&self, line: usize) -> Option<&String> {
        if self.firsts.is_empty() {
            return None;
        }
        let index = self
            .firsts
            .partition_point(|&first| first <= line)
            .saturating_sub(1);
        self.ids.get(index)
    }

    /// Say whether the store has more history above the oldest message on screen,
    /// and in whose words. Set before `sync`, which counts the line that says so.
    pub fn set_more_above(&mut self, more: bool, line: &'static str) {
        self.more_above = more;
        self.more_above_line = line;
    }

    /// The line where this message's own content begins, under its day separator.
    pub fn body_top_of(&self, id: &str) -> Option<usize> {
        let at = self.ids.iter().position(|each| each == id)?;
        self.bodies.get(at).copied()
    }

    /// The lines to draw: only the messages that overlap the viewport.
    ///
    /// `from_bottom` is how far the view is scrolled up from the newest line, so
    /// 0 is the bottom. `height` is the viewport in lines.
    pub fn visible(
        &self,
        messages: &[Message],
        width: u16,
        height: usize,
        from_bottom: usize,
        names: bool,
    ) -> Vec<Line<'static>> {
        if height == 0 || self.firsts.is_empty() {
            return Vec::new();
        }
        let start = self.total.saturating_sub(height.saturating_add(from_bottom));
        let end = start.saturating_add(height).min(self.total);
        if start >= end {
            return Vec::new();
        }
        // The message that contains `start` is the last one whose first line is
        // at or above it. Starting at the next one would lose the tail of a
        // message that straddles the top of the viewport.
        let first = self
            .firsts
            .partition_point(|&line| line <= start)
            .saturating_sub(1);
        let mut out: Vec<Line<'static>> = Vec::with_capacity(end - start);
        // The first line of the thread says there is more history above, so it is
        // on screen exactly when the reader is at the top of what is loaded and
        // gone as soon as they scroll away from it.
        if self.more_above && start == 0 {
            out.push(Line::from(ratatui::text::Span::styled(
                self.more_above_line,
                ratatui::style::Style::default().fg(crate::ui::palette::DIM),
            )));
        }
        for index in first..messages.len() {
            let top = self.firsts[index];
            if top >= end {
                break;
            }
            // Wrapped here, exactly as `measure` wrapped it, so one entry in
            // this vector is one row on screen.
            let mut lines = Vec::new();
            // The separator belongs to the message that starts the day, so the
            // index and the drawing agree about which line it sits on.
            if index == 0 || day_of(messages[index - 1].ts) != day_of(messages[index].ts) {
                lines.push(Line::from(ratatui::text::Span::styled(
                    crate::ui::day_line(messages[index].ts, now_ms()),
                    ratatui::style::Style::default().fg(crate::ui::palette::DIM),
                )));
            }
            lines.extend(wrap_lines(
                message_lines(&messages[index], width, named(index, messages, names)),
                width,
            ));
            for (offset, line) in lines.into_iter().enumerate() {
                let at = top + offset;
                if at >= start && at < end {
                    out.push(line);
                }
            }
        }
        out.truncate(end - start);
        if let Some(divider) = self.divider
            && divider >= start
            && divider < end
        {
            let at = (divider - start).min(out.len());
            out.insert(
                at,
                Line::from(ratatui::text::Span::styled(
                    " unread messages",
                    ratatui::style::Style::default()
                        .fg(crate::ui::palette::ACCENT)
                        .add_modifier(ratatui::style::Modifier::BOLD),
                )),
            );
        }
        out
    }
}

/// How many visual lines one message takes at this width.
///
/// This is the count of [`wrap_lines`], not a guess: the frame draws the same
/// wrapped lines, so the number the index holds is the number of rows the
/// paragraph takes. Measuring and drawing must not be two opinions about the
/// same message.
/// A cheap fingerprint of everything `measure` reads. Hashing is far cheaper
/// than wrapping, and it catches every change a message can make in place: the
/// ids staying the same says nothing about what the rows will say.
fn measure_stamp(message: &Message) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::mem::discriminant(&message.kind).hash(&mut hasher);
    std::mem::discriminant(&message.ack).hash(&mut hasher);
    message.sender_name.hash(&mut hasher);
    message.ts.hash(&mut hasher);
    message.from_me.hash(&mut hasher);
    message.text.hash(&mut hasher);
    message.reply_preview.hash(&mut hasher);
    message.view_once.hash(&mut hasher);
    message.forwarded.hash(&mut hasher);
    message.expires_at.hash(&mut hasher);
    if let Some(media) = message.media.as_ref() {
        std::mem::discriminant(&media.state).hash(&mut hasher);
        media.local_path.hash(&mut hasher);
    }
    if let Some(poll) = message.poll.as_ref() {
        poll.question.hash(&mut hasher);
        poll.max_answers.hash(&mut hasher);
        poll.my_votes.hash(&mut hasher);
        for option in &poll.options {
            option.name.hash(&mut hasher);
            option.votes.hash(&mut hasher);
        }
    }
    for reaction in &message.reactions {
        reaction.emoji.hash(&mut hasher);
    }
    if let Some(location) = message.location.as_ref() {
        location.latitude.to_bits().hash(&mut hasher);
        location.longitude.to_bits().hash(&mut hasher);
        location.live.hash(&mut hasher);
        location.name.hash(&mut hasher);
        location.address.hash(&mut hasher);
    }
    if let Some(contacts) = message.contacts.as_ref() {
        for contact in contacts {
            contact.name.hash(&mut hasher);
            contact.phone.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// The local day a millisecond stamp falls on, as a number a comparison can use.
fn day_of(ts: i64) -> i64 {
    use chrono::{Datelike, Local, TimeZone};
    Local
        .timestamp_millis_opt(ts)
        .single()
        .map(|at| at.date_naive().num_days_from_ce() as i64)
        .unwrap_or(ts / 86_400_000)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Whether a message carries its sender's name.
///
/// A name says who is speaking, so it is drawn where that changes: the first
/// message of a run from one person, in a chat where several people speak. The
/// messages after it in the run are theirs by position, and repeating the name on
/// each one is a row spent to say nothing - which is what WhatsApp Web does, and
/// what the index has to measure so that the lines and the cursor still agree.
fn named(index: usize, messages: &[Message], names: bool) -> bool {
    if !names {
        return false;
    }
    let message = &messages[index];
    // An own message is nobody else's, so its name says nothing: WhatsApp Web does
    // not draw one, and the tick on that row already says the message is this
    // account's.
    if message.from_me || message.sender_name.is_empty() {
        return false;
    }
    index == 0
        || messages[index - 1].sender_name != message.sender_name
        || messages[index - 1].from_me != message.from_me
}

fn measure(message: &Message, width: u16, name: bool) -> usize {
    if width == 0 {
        return 0;
    }
    let lines = message_lines(message, width, name);
    wrap_lines(lines, width).len().max(1)
}

/// Wrap each logical line to `width` cells, so one returned line is exactly one
/// row on screen.
///
/// Word wrapping where there is a space to break at, and a hard break when a
/// single word is wider than the column. Styles travel with the characters,
/// because a split span is still the same span.
pub(crate) fn wrap_lines(lines: Vec<Line<'static>>, width: u16) -> Vec<Line<'static>> {
    use unicode_width::UnicodeWidthChar;

    let width = width as usize;
    if width == 0 {
        return lines;
    }
    let mut out: Vec<Line<'static>> = Vec::new();
    for line in lines {
        // The column a line starts in is part of where it sits. A row that
        // wrapped and dropped it slid one place left, which made every wrapped
        // message ragged down its own left edge.
        let indent = line
            .spans
            .iter()
            .flat_map(|span| span.content.chars())
            .take_while(|ch| *ch == ' ')
            .count()
            .min(width.saturating_sub(1) as usize);
        let mut chars: Vec<(char, ratatui::style::Style)> = Vec::new();
        for span in &line.spans {
            for ch in span.content.chars() {
                chars.push((ch, span.style));
            }
        }
        if chars.is_empty() {
            out.push(Line::from(Vec::<ratatui::text::Span>::new()));
            continue;
        }
        let mut row: Vec<(char, ratatui::style::Style)> = Vec::new();
        let mut used = 0usize;
        let mut last_space: Option<usize> = None;
        for (ch, style) in chars {
            let w = ch.width().unwrap_or(0);
            if used + w > width && !row.is_empty() {
                let split = last_space.unwrap_or(row.len());
                let tail: Vec<(char, ratatui::style::Style)> = row.split_off(split);
                let tail = if tail.first().map(|(c, _)| *c == ' ').unwrap_or(false) {
                    tail.into_iter().skip(1).collect()
                } else {
                    tail
                };
                out.push(row_to_line(row));
                // The indent comes back only when the break was at a space. A
                // word too long for the line breaks mid-word, and there the
                // letters simply carry on: shifting them would change how many
                // rows the line takes, which is the one thing the index and the
                // paragraph have to agree on.
                let style = tail.first().map(|(_, style)| *style).unwrap_or_default();
                row = if last_space.is_some() {
                    vec![(' ', style); indent]
                } else {
                    Vec::new()
                };
                row.extend(tail);
                used = row.iter().map(|(c, _)| c.width().unwrap_or(0)).sum();
                last_space = row
                    .iter()
                    .rposition(|(c, _)| *c == ' ')
                    .filter(|at| *at >= indent);
            }
            // A space only offers a break when something is already on the
            // row. Breaking at the indent itself would push an empty row and
            // make every later row start one column further in.
            if ch == ' ' && row.len() > indent {
                last_space = Some(row.len());
            }
            used += w;
            row.push((ch, style));
        }
        out.push(row_to_line(row));
    }
    out
}

fn row_to_line(row: Vec<(char, ratatui::style::Style)>) -> Line<'static> {
    let mut spans: Vec<ratatui::text::Span<'static>> = Vec::new();
    for (ch, style) in row {
        match spans.last_mut() {
            Some(last) if last.style == style => last.content.to_mut().push(ch),
            _ => spans.push(ratatui::text::Span::styled(ch.to_string(), style)),
        }
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    /// A message edited in place keeps its id and changes its words. The cached
    /// height belonged to the old words, so the index has to measure it again or
    /// the thread draws a row off the divider and the anchor.
    /// A wrapped line keeps the column it started in. Without this the second
    /// row of every indented line slid one place left, which read as a ragged
    /// left edge down the whole thread.
    #[test]
    fn a_wrapped_line_keeps_the_indent_it_started_with() {
        let indent = |line: &Line<'_>| {
            line.spans
                .iter()
                .flat_map(|span| span.content.chars())
                .take_while(|ch| *ch == ' ')
                .count()
        };

        let wrapped = wrap_lines(
            vec![Line::from(
                " a line long enough to wrap more than once at this width",
            )],
            16,
        );
        assert!(wrapped.len() > 2, "the line wraps more than once");
        let want = indent(&wrapped[0]);
        assert!(want > 0, "the line was indented to begin with");
        for (row, line) in wrapped.iter().enumerate() {
            assert_eq!(
                indent(line),
                want,
                "row {row} starts in a different column: {line:?}"
            );
        }

        // A line with no indent still has none on the rows it wraps onto.
        let plain = wrap_lines(
            vec![Line::from("a line long enough to wrap more than once here")],
            16,
        );
        assert!(plain.len() > 1, "it wraps");
        for (row, line) in plain.iter().enumerate() {
            assert_eq!(indent(line), 0, "row {row} stays at the edge: {line:?}");
        }
    }

    #[test]
    fn an_edit_that_makes_a_message_longer_is_measured_again() {
        let mut index = LineIndex::default();
        let mut message = Message::new("m1", "c@s.whatsapp.net", 1);
        message.text = Some(String::from("short"));
        index.sync(&[message.clone()], 40, true, None);
        let before = index.total();

        message.text = Some(String::from(
            "a much longer text that wraps over several lines at this width, quite long",
        ));
        message.edited_at = Some(2);
        index.sync(&[message], 40, true, None);
        assert!(
            index.total() > before,
            "the index measured the new words: {} against {}",
            index.total(),
            before
        );
    }

    /// A poll's card grows as its options arrive and its id never changes, so
    /// the same stale-height trap applies: the question alone was measured
    /// first, then every option adds a row under it.
    #[test]
    fn a_poll_whose_options_arrive_is_measured_again() {
        let mut index = LineIndex::default();
        let mut message = Message::new("p1", "c@s.whatsapp.net", 1);
        message.kind = MessageKind::Poll;
        message.poll = Some(Poll {
            question: String::from("Where?"),
            options: Vec::new(),
            max_answers: 1,
            my_votes: Vec::new(),
        });
        index.sync(&[message.clone()], 40, true, None);
        let before = index.total();

        message.poll = Some(Poll {
            question: String::from("Where?"),
            options: vec![
                PollOption {
                    name: String::from("Here"),
                    votes: 0,
                    voters: None,
                },
                PollOption {
                    name: String::from("There"),
                    votes: 0,
                    voters: None,
                },
            ],
            max_answers: 1,
            my_votes: Vec::new(),
        });
        index.sync(&[message], 40, true, None);
        assert!(
            index.total() > before,
            "the index measured the options: {} against {}",
            index.total(),
            before
        );
    }

    use super::*;
    use joney_protocol::{Message, MessageKind, Poll, PollOption};

    fn message(id: &str, text: &str) -> Message {
        let mut m = Message::new(id.to_string(), "c@s.whatsapp.net".to_string(), 1_700_000_000_000);
        m.sender_name = "Aarav".into();
        m.kind = MessageKind::Text;
        m.text = Some(text.to_string());
        m
    }

    fn line_text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.to_string())
            .collect::<String>()
    }

    #[test]
    fn the_total_is_the_sum_of_what_each_message_takes() {
        let messages = vec![
            message("a", "hello"),
            message(
                "b",
                "a much longer message that has to wrap when the column is narrow, because a line of sixty characters cannot fit in thirty",
            ),
        ];
        let mut index = LineIndex::default();
        index.sync(&messages, 30, true, None);
        let sum: usize = messages
            .iter()
            .map(|m| index.height_of(&m.id).expect("measured"))
            .sum();
        assert_eq!(
            index.total(),
            sum + 1,
            "one day separator above the first message, every message here being on the same day"
        );
        assert!(
            index.height_of("b").expect("measured") > index.height_of("a").expect("measured"),
            "the long message wraps and the short one does not"
        );
    }

    #[test]
    fn a_new_day_puts_a_separator_above_its_first_message() {
        let day = 86_400_000i64;
        let start = 1_700_000_000_000i64;
        let mut a = message("a", "hello");
        a.ts = start;
        let mut b = message("b", "still the same day");
        b.ts = start + 60_000;
        let mut c = message("c", "the next day");
        c.ts = start + 2 * day;
        let messages = vec![a, b, c];
        let mut index = LineIndex::default();
        index.sync(&messages, 40, true, None);
        let heights: usize = messages
            .iter()
            .map(|m| index.height_of(&m.id).expect("measured"))
            .sum();
        assert_eq!(
            index.total(),
            heights + 2,
            "one separator above each day's first message, and none above the second message of a day"
        );
        let texts: Vec<String> = index
            .visible(&messages, 40, 12, 0, true)
            .iter()
            .map(line_text)
            .collect();
        let label = crate::ui::day_line(start + 2 * day, now_ms());
        let at = texts
            .iter()
            .position(|text| *text == label)
            .expect("the second day is labelled");
        assert!(
            texts[at + 1..]
                .iter()
                .take(2)
                .any(|text| text.contains("the next day")),
            "the label sits directly above the first message of its day, above its name line: {texts:?}"
        );
        assert_eq!(
            texts.iter().filter(|text| *text == &label).count(),
            1,
            "one label per day: {texts:?}"
        );
    }

    #[test]
    fn a_second_sync_of_the_same_window_measures_nothing_again() {
        let messages = vec![message("a", "hello"), message("b", "hi")];
        let mut index = LineIndex::default();
        index.sync(&messages, 40, true, None);
        let total = index.total();
        index.sync(&messages, 40, true, None);
        assert_eq!(index.total(), total);
    }

    #[test]
    fn a_new_page_at_the_top_keeps_the_heights_it_already_had() {
        let mut messages = vec![message("b", "hi"), message("c", "there")];
        let mut index = LineIndex::default();
        index.sync(&messages, 40, true, None);
        let before = index.total();
        messages.insert(0, message("a", "hello"));
        index.sync(&messages, 40, true, None);
        assert!(index.total() > before);
        assert!(index.height_of("c").is_some_and(|height| height > 0));
    }

    #[test]
    fn a_new_width_measures_again() {
        let long = message(
            "a",
            "this is a message long enough to wrap at a narrow width but not at a wide one, or so the test hopes",
        );
        let messages = vec![long];
        let mut index = LineIndex::default();
        index.sync(&messages, 20, true, None);
        let narrow = index.total();
        index.sync(&messages, 120, true, None);
        let wide = index.total();
        assert!(
            narrow > wide,
            "narrow {narrow} should wrap more than wide {wide}"
        );
    }

    #[test]
    fn the_viewport_gets_exactly_its_own_height_of_lines() {
        let messages: Vec<Message> = (0..20)
            .map(|i| message(&format!("m{i}"), &format!("message number {i}")))
            .collect();
        let mut index = LineIndex::default();
        index.sync(&messages, 60, true, None);
        let visible = index.visible(&messages, 60, 5, 0, true);
        assert_eq!(visible.len(), 5);
    }

    #[test]
    fn scrolling_up_moves_by_lines_not_messages() {
        let messages: Vec<Message> = (0..10)
            .map(|i| message(&format!("m{i}"), &format!("message {i}")))
            .collect();
        let mut index = LineIndex::default();
        index.sync(&messages, 60, true, None);
        let bottom = index.visible(&messages, 60, 3, 0, true);
        let up = index.visible(&messages, 60, 3, 2, true);
        assert_eq!(bottom.len(), 3);
        assert_eq!(up.len(), 3);
        let bottom_text: Vec<String> = bottom.iter().map(line_text).collect();
        let up_text: Vec<String> = up.iter().map(line_text).collect();
        let bottom_all = bottom_text.join("\n");
        let up_all = up_text.join("\n");
        assert!(
            bottom_all.contains("message 9"),
            "the bottom viewport ends on the newest message: {bottom_all:?}"
        );
        assert!(
            up_all.contains("message 8"),
            "two lines up reaches the message before it: {up_all:?}"
        );
        assert!(
            !up_all.contains("message 9"),
            "and no longer shows the newest one: {up_all:?}"
        );
    }
}
