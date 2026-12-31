//! Avatars (ui-spec 5.9): a picture reduced to 32 by 32 pixels, cached as a 3 KB
//! blob, and drawn as coloured cells. A card shows initials when there is no
//! picture or it cannot be read, so a card never has a hole in it.
//!
//! The picture is never kept at its own size. `image` decodes it, it is reduced
//! once, and what is held is the small version - the whole point of 5.9's number.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use crate::themes::Skin;

/// One side of the picture, in pixels. 5.9 fixes it: 32 by 32 RGB is 3 KB.
pub const SIDE: u32 = 32;

/// How many cells a picture is drawn across and down. A terminal cell is about
/// twice as tall as it is wide, so 8 by 4 cells covers a square picture without
/// stretching it.
pub const CELLS_ACROSS: u16 = 8;
pub const CELLS_DOWN: u16 = 4;

/// A picture, reduced. Pixels are row-major, three bytes each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Avatar {
    pub px: Vec<[u8; 3]>,
}

impl Avatar {
    /// The upper and lower half of one drawn cell: the average of the pixels
    /// above the cell's midline and below it, drawn as a half block. Two halves
    /// to a cell is twice the detail a solid block would give, and it is how the
    /// rest of this client draws a picture.
    pub fn cell(&self, across: u16, down: u16) -> ([u8; 3], [u8; 3]) {
        self.cell_in(across, down, CELLS_ACROSS, CELLS_DOWN)
    }

    /// The same for a grid of any size, so a picture fits a smaller tile rather
    /// than being cropped by it.
    pub fn cell_in(
        &self,
        across: u16,
        down: u16,
        of_across: u16,
        of_down: u16,
    ) -> ([u8; 3], [u8; 3]) {
        let wide = (SIDE / of_across.max(1) as u32).max(1);
        let tall = (SIDE / of_down.max(1) as u32).max(1);
        let (x0, y0) = (across as u32 * wide, down as u32 * tall);
        let half = tall / 2;
        let average = |from: u32, to: u32| -> [u8; 3] {
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for y in from..to.min(SIDE) {
                for x in x0..(x0 + wide).min(SIDE) {
                    if let Some(px) = self.px.get((y * SIDE + x) as usize) {
                        r += px[0] as u32;
                        g += px[1] as u32;
                        b += px[2] as u32;
                        n += 1;
                    }
                }
            }
            if n == 0 {
                return [0, 0, 0];
            }
            [(r / n) as u8, (g / n) as u8, (b / n) as u8]
        };
        (average(y0, y0 + half), average(y0 + half, y0 + tall))
    }
}

/// Read a picture the daemon wrote. The three formats this crate carries are
/// read and anything else is an error, which the card turns into initials rather
/// than into a guess about what the bytes were.
pub fn decode(bytes: &[u8]) -> Result<Avatar, String> {
    let picture =
        image::load_from_memory(bytes).map_err(|e| format!("that picture cannot be read: {e}"))?;
    let small = picture
        .resize_exact(SIDE, SIDE, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mut px = Vec::with_capacity((SIDE * SIDE) as usize);
    for pixel in small.pixels() {
        px.push([pixel[0], pixel[1], pixel[2]]);
    }
    Ok(Avatar { px })
}

/// The letters a card shows when there is no picture: the first letter of the
/// first two words of the name, which is what the web shows for the same case.
pub fn initials(name: &str) -> String {
    let letters: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .collect();
    if letters.is_empty() {
        return String::from("?");
    }
    letters.to_uppercase()
}

/// Where a picture is kept between runs: the user's cache directory, one 3 KB
/// file per chat. A machine with no cache directory keeps none, and the picture
/// is asked for again rather than written somewhere odd.
pub fn cache_path(jid: &str) -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".cache"))
        })?;
    let name: String = jid
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    Some(base.join("joney").join("avatars").join(format!("{name}.rgb")))
}

pub fn read_cached(jid: &str) -> Option<Avatar> {
    read_from(&cache_path(jid)?)
}

pub fn write_cached(jid: &str, avatar: &Avatar) {
    if let Some(path) = cache_path(jid) {
        write_to(&path, avatar);
    }
}

fn read_from(path: &std::path::Path) -> Option<Avatar> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() != (SIDE * SIDE * 3) as usize {
        return None;
    }
    Some(Avatar {
        px: bytes.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
    })
}

fn write_to(path: &std::path::Path, avatar: &Avatar) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut bytes = Vec::with_capacity(avatar.px.len() * 3);
    for pixel in &avatar.px {
        bytes.extend_from_slice(pixel);
    }
    // a cache that cannot be written is a picture fetched again, not a failure
    let _ = std::fs::write(path, bytes);
}

/// Draw the picture into the cells it is given, or as much of it as fits. A cell
/// is a space with the block's colour behind it, which is how a terminal draws a
/// solid block.
pub fn draw(buf: &mut Buffer, area: Rect, avatar: &Avatar, _s: &Skin) {
    let across = CELLS_ACROSS.min(area.width);
    let down = CELLS_DOWN.min(area.height);
    for down_at in 0..down {
        for across_at in 0..across {
            if let Some(cell) = buf.cell_mut((area.x + across_at, area.y + down_at)) {
                let (top, bottom) = avatar.cell(across_at, down_at);
                cell.set_symbol("▀");
                cell.set_fg(Color::Rgb(top[0], top[1], top[2]));
                cell.set_bg(Color::Rgb(bottom[0], bottom[1], bottom[2]));
            }
        }
    }
}

/// The picture fitted into whatever cells it is given, so a four by two tile in
/// the chat list shows the whole face rather than its corner.
pub fn draw_fitted(buf: &mut Buffer, area: Rect, avatar: &Avatar, _s: &Skin) {
    let (across, down) = (area.width.max(1), area.height.max(1));
    for down_at in 0..down {
        for across_at in 0..across {
            if let Some(cell) = buf.cell_mut((area.x + across_at, area.y + down_at)) {
                let (top, bottom) = avatar.cell_in(across_at, down_at, across, down);
                cell.set_symbol("▀");
                cell.set_fg(Color::Rgb(top[0], top[1], top[2]));
                cell.set_bg(Color::Rgb(bottom[0], bottom[1], bottom[2]));
            }
        }
    }
}

/// The letters a card shows when there is no picture, in the card's own ink.
pub fn draw_initials(buf: &mut Buffer, area: Rect, name: &str, s: &Skin) {
    let letters = initials(name);
    let wide = letters.chars().count() as u16;
    let x = area.x + area.width.saturating_sub(wide) / 2;
    let y = area.y + area.height / 2;
    for (at, c) in letters.chars().enumerate() {
        if let Some(cell) = buf.cell_mut((x + at as u16, y)) {
            cell.set_symbol(&c.to_string());
            cell.set_fg(s.text.into());
            cell.set_bg(s.panel.into());
        }
    }
}

/// Whatever the card should show in the tile: the picture when there is one and
/// the letters when there is not.
pub fn draw_tile(buf: &mut Buffer, area: Rect, name: &str, avatar: Option<&Avatar>, s: &Skin) {
    match avatar {
        Some(avatar) => draw(buf, area, avatar, s),
        None => {
            for y in area.y..area.y.saturating_add(area.height) {
                for x in area.x..area.x.saturating_add(area.width) {
                    if let Some(cell) = buf.cell_mut((x, y)) {
                        cell.set_symbol(" ");
                        cell.set_bg(s.panel.into());
                    }
                }
            }
            draw_initials(buf, area, name, s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(side: u32, rgb: [u8; 3]) -> Vec<u8> {
        use image::ImageEncoder;
        let pixels: Vec<u8> = rgb
            .iter()
            .copied()
            .cycle()
            .take((side * side * 3) as usize)
            .collect();
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(&pixels, side, side, image::ExtendedColorType::Rgb8)
            .expect("the test picture encodes");
        bytes
    }

    #[test]
    fn a_picture_is_reduced_to_thirty_two_squares() {
        let avatar = decode(&picture(64, [255, 0, 0])).expect("a png decodes");
        assert_eq!(avatar.px.len(), (SIDE * SIDE) as usize);
        assert!(
            avatar.px.iter().all(|px| px[0] > 200 && px[1] < 40 && px[2] < 40),
            "a red picture stays red when it is made small"
        );
    }

    #[test]
    fn a_cell_is_the_average_of_what_is_under_it() {
        let mut avatar = Avatar { px: vec![[0, 0, 0]; (SIDE * SIDE) as usize] };
        // the right half of the picture is white, and so is the top
        for y in 0..SIDE {
            for x in (SIDE / 2)..SIDE {
                avatar.px[(y * SIDE + x) as usize] = [255, 255, 255];
            }
        }
        assert_eq!(
            avatar.cell(0, 0),
            ([0, 0, 0], [0, 0, 0]),
            "the left of the tile is the left of the picture"
        );
        assert_eq!(
            avatar.cell(CELLS_ACROSS - 1, 0),
            ([255, 255, 255], [255, 255, 255]),
            "and the right is the right"
        );
        let mut top = Avatar { px: vec![[0, 0, 0]; (SIDE * SIDE) as usize] };
        for y in 0..(SIDE / 2) {
            for x in 0..SIDE {
                top.px[(y * SIDE + x) as usize] = [255, 255, 255];
            }
        }
        assert_eq!(
            top.cell(0, 0),
            ([255, 255, 255], [0, 0, 0]),
            "a white top is the upper half of the cell"
        );
    }

    #[test]
    fn a_picture_that_cannot_be_read_is_an_error_and_not_a_guess() {
        assert!(decode(b"this is not a picture").is_err());
    }

    #[test]
    fn initials_are_the_first_letter_of_two_words() {
        assert_eq!(initials("Riya Sharma"), "RS");
        assert_eq!(initials("rachael"), "R");
        assert_eq!(initials("  "), "?");
        assert_eq!(initials("919876543210"), "9");
    }

    #[test]
    fn a_cached_picture_comes_back_the_same() {
        let avatar = decode(&picture(40, [10, 20, 30])).expect("a png decodes");
        let path = std::env::temp_dir().join("joney-avatar-test.rgb");
        write_to(&path, &avatar);
        let back = read_from(&path).expect("what was written is read");
        assert_eq!(back.px.len(), avatar.px.len());
        assert_eq!(back.px[0], avatar.px[0]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_cache_file_of_the_wrong_size_is_not_a_picture() {
        let path = std::env::temp_dir().join("joney-avatar-short.rgb");
        std::fs::write(&path, [0u8; 12]).expect("the short file is written");
        assert!(read_from(&path).is_none(), "half a picture is not a picture");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_card_without_a_picture_draws_its_initials() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let (w, h) = (24u16, 8u16);
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        draw_tile(&mut buf, Rect::new(2, 2, CELLS_ACROSS, CELLS_DOWN), "Riya Sharma", None, s);
        let mut drawn = String::new();
        for y in 2..(2 + CELLS_DOWN) {
            for x in 2..(2 + CELLS_ACROSS) {
                drawn.push_str(buf[(x, y)].symbol());
            }
            drawn.push('\n');
        }
        assert!(drawn.contains('R') && drawn.contains('S'), "{drawn}");
    }
}

/// The first rows of a card share their width with the picture in its corner, so
/// they start after it. The picture is drawn over the card, which is why this
/// only moves the words: nothing can paint over the face.
pub fn beside(
    lines: Vec<ratatui::text::Line<'static>>,
    lead: usize,
) -> Vec<ratatui::text::Line<'static>> {
    let tall = usize::from(CELLS_DOWN);
    lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            if i >= tall {
                return line;
            }
            let mut spans = vec![ratatui::text::Span::raw(" ".repeat(lead))];
            spans.extend(line.spans);
            ratatui::text::Line::from(spans)
        })
        .collect()
}
