//!
//! The file picker for sending an attachment (ui-spec 10.9).
//!
//! It lists one directory at a time and nothing else: no search, no preview, no
//! recent list. A picker that tried to be a file manager would be a worse file
//! manager than the one the person already has open next to it.
//!
//! Reading a directory can fail, and a picker that showed an empty list when it
//! failed would look like an empty folder. The error travels with the picker and
//! is drawn where the listing would be.

use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::ui::{overlay_block, palette, truncate};

/// How many entries are on screen at once.
pub const VISIBLE: usize = 12;

/// One row of the listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
    pub bytes: u64,
}

/// What a key did in the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Still open.
    Stayed,
    /// This file was chosen.
    Chose(PathBuf),
    /// Closed with nothing chosen.
    Closed,
}

/// The picker, as the screen holds it.
#[derive(Debug, Clone)]
pub struct Picker {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub selected: usize,
    /// Why the listing is empty, when it is empty because of a failure.
    pub error: Option<String>,
}

impl Picker {
    /// Open a directory. A failure to read it is kept, not swallowed.
    pub fn open(dir: impl AsRef<Path>) -> Picker {
        let dir = dir.as_ref().to_path_buf();
        let mut picker = Picker {
            dir,
            entries: Vec::new(),
            selected: 0,
            error: None,
        };
        picker.reload();
        picker
    }

    /// The directory a picker should start in: the home directory, or the root
    /// if there is no home to speak of.
    pub fn starting_dir() -> PathBuf {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    fn reload(&mut self) {
        self.entries.clear();
        self.selected = 0;
        self.error = None;
        let read = match std::fs::read_dir(&self.dir) {
            Ok(read) => read,
            Err(e) => {
                self.error = Some(format!("{}: {e}", self.dir.display()));
                return;
            }
        };
        let mut entries: Vec<Entry> = read
            .filter_map(|item| item.ok())
            .filter_map(|item| {
                let path = item.path();
                let meta = item.metadata().ok()?;
                let name = item.file_name().to_string_lossy().into_owned();
                Some(Entry {
                    name,
                    path,
                    dir: meta.is_dir(),
                    bytes: if meta.is_dir() { 0 } else { meta.len() },
                })
            })
            .collect();
        // Folders first, then names, case-insensitively: the order a person
        // expects when they are looking for a folder to walk into.
        entries.sort_by(|a, b| {
            b.dir.cmp(&a.dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        self.entries = entries;
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.entries.len() {
            self.selected += 1;
        }
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }

    /// Enter: walk into a folder, or choose a file.
    pub fn enter(&mut self) -> Outcome {
        match self.selected_entry() {
            Some(entry) if entry.dir => {
                self.dir = entry.path.clone();
                self.reload();
                Outcome::Stayed
            }
            Some(entry) => Outcome::Chose(entry.path.clone()),
            None => Outcome::Stayed,
        }
    }

    /// Backspace: up one directory, and out of the picker at the top.
    pub fn back(&mut self) -> Outcome {
        match self.dir.parent() {
            Some(parent) if parent != self.dir => {
                let previous = self.dir.clone();
                self.dir = parent.to_path_buf();
                self.reload();
                // Land on the folder that was just left, so going up and down
                // again is not a hunt.
                if let Some(index) = self.entries.iter().position(|e| e.path == previous) {
                    self.selected = index;
                }
                Outcome::Stayed
            }
            _ => Outcome::Closed,
        }
    }

    fn lines(&self, width: usize, rows: usize) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        out.push(Line::from(Span::styled(
            format!(" {}", truncate(&self.dir.display().to_string(), width)),
            Style::default().fg(palette::DIM),
        )));
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(palette::LINE),
        )));

        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {error}"),
                Style::default().fg(palette::DANGER),
            )));
            return out;
        }
        if self.entries.is_empty() {
            out.push(Line::from(Span::styled(
                " this folder is empty",
                Style::default().fg(palette::FAINT),
            )));
            return out;
        }

        // The folder, the rule and the key line are not the list, so the page is
        // what is left of the card after them. A fixed page of twelve entries drew
        // to the bottom of a 64x16 frame and took the key line with it.
        let page = VISIBLE.min(rows.saturating_sub(3)).max(1);
        let start = self.selected.saturating_sub(page - 1);
        for (index, entry) in self.entries.iter().enumerate().skip(start).take(page) {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(palette::GROUND)
                    .bg(palette::ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else if entry.dir {
                Style::default().fg(palette::TEXT)
            } else {
                Style::default().fg(palette::DIM)
            };
            let marker = if entry.dir { "▸ " } else { "  " };
            let size = if entry.dir {
                String::new()
            } else {
                format!("  {}", bytes(entry.bytes))
            };
            let room = width.saturating_sub(size.chars().count() + 3);
            out.push(Line::from(vec![
                Span::styled(format!(" {marker}{}", truncate(&entry.name, room)), style),
                Span::styled(size, style),
            ]));
        }
        out.push(Line::from(Span::styled(
            " enter opens · backspace goes up · esc closes",
            Style::default().fg(palette::FAINT),
        )));
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect) {
        let width = 64.min(area.width);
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

        let block = overlay_block("send a file");
        let inner = block.inner(rect);
        block.render(rect, buf);
        Paragraph::new(lines).render(inner, buf);
    }
}

/// A size as a person reads it, with one decimal only where it helps.
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = count as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{count} B")
    } else if value >= 10.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The card is only as tall as the frame allows. A fixed page of twelve
    /// entries drew to the bottom of a 64x16 frame and took the key line with it.
    #[test]
    fn a_long_folder_keeps_the_cursor_and_the_keys() {
        let dir = scratch("long");
        for n in 0..20 {
            fs::write(dir.join(format!("file {n}.txt")), b"x").unwrap();
        }
        let mut picker = Picker::open(&dir);
        for _ in 0..19 {
            picker.down();
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, 64, 16));
        picker.draw(&mut buf, Rect::new(0, 0, 64, 16));
        let mut card = String::new();
        for y in 0..16 {
            for x in 0..64 {
                card.push_str(buf[(x, y)].symbol());
            }
            card.push('\n');
        }
        for row in card.lines() {
            println!("|{row}|");
        }
        assert!(card.contains("file 19.txt"), "the cursor is on screen: {card}");
        assert!(card.contains("esc closes"), "and the keys: {card}");
        fs::remove_dir_all(&dir).ok();
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("joney-picker-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn folders_come_first_then_files_by_name() {
        let dir = scratch("order");
        fs::write(dir.join("b.txt"), b"x").unwrap();
        fs::write(dir.join("A.txt"), b"x").unwrap();
        fs::create_dir(dir.join("zoo")).unwrap();

        let picker = Picker::open(&dir);
        let names: Vec<&str> = picker.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["zoo", "A.txt", "b.txt"]);
        assert!(picker.entries[0].dir);
        assert_eq!(picker.entries[1].bytes, 1);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn enter_walks_into_a_folder_and_chooses_a_file() {
        let dir = scratch("walk");
        fs::create_dir(dir.join("inner")).unwrap();
        fs::write(dir.join("inner").join("note.txt"), b"hello").unwrap();
        fs::write(dir.join("photo.png"), b"png").unwrap();

        let mut picker = Picker::open(&dir);
        // The folder sorts first, so enter walks in.
        assert_eq!(picker.enter(), Outcome::Stayed);
        assert!(picker.dir.ends_with("inner"));
        assert_eq!(picker.entries.len(), 1);
        match picker.enter() {
            Outcome::Chose(path) => assert!(path.ends_with("note.txt")),
            other => panic!("{other:?}"),
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn going_up_lands_on_the_folder_it_came_from_and_leaves_at_the_top() {
        let dir = scratch("up");
        fs::create_dir(dir.join("inner")).unwrap();
        fs::write(dir.join("a.txt"), b"x").unwrap();

        let mut picker = Picker::open(dir.join("inner"));
        assert_eq!(picker.back(), Outcome::Stayed);
        assert_eq!(picker.dir, dir);
        assert_eq!(
            picker.selected_entry().map(|e| e.name.as_str()),
            Some("inner"),
            "the cursor is on the folder it just left"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_directory_that_cannot_be_read_says_so_instead_of_looking_empty() {
        let dir = scratch("missing");
        let gone = dir.join("not-there");
        let picker = Picker::open(&gone);
        assert!(picker.entries.is_empty());
        let error = picker.error.expect("an error, not a shrug");
        assert!(error.contains("not-there"), "{error}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_size_reads_the_way_a_person_says_it() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(999), "999 B");
        assert_eq!(bytes(1024), "1.0 KB");
        assert_eq!(bytes(10 * 1024), "10 KB");
        assert_eq!(bytes(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn the_box_draws_the_path_the_entries_and_the_hint() {
        let dir = scratch("draw");
        fs::write(dir.join("photo.png"), b"png").unwrap();
        let picker = Picker::open(&dir);
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 24));
        picker.draw(&mut buf, Rect::new(0, 0, 80, 24));
        let mut text = String::new();
        for y in 0..24u16 {
            for x in 0..80u16 {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("send a file"), "the title: {text}");
        assert!(text.contains("photo.png"), "the entry: {text}");
        assert!(text.contains("3 B"), "and its size: {text}");
        fs::remove_dir_all(&dir).ok();
    }
}
