//! A decoded image as terminal cells, and the cache that holds a few of them.
//!
//! The rule from ui-spec 9.1 is that an image is decoded at the size it will be
//! drawn, never at full resolution, and that what is held afterwards is the cell
//! grid rather than the pixels. A 4,000 px photo must never exist in memory in
//! this process, so nothing here takes a decoder: the daemon decodes to a small
//! RGB grid and hands it over, and this module turns that grid into cells.
//!
//! Cells are two pixels tall because a terminal cell is about twice as tall as
//! it is wide, which is the same trick the QR screen uses.

use std::collections::HashSet;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

/// One cell of a decoded image: the glyph, and the two colours it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileCell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
}

/// A decoded image, as the cells it will be drawn with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    width: u16,
    height: u16,
    cells: Vec<TileCell>,
}

impl Tile {
    /// Build a tile from its cells, or `None` when the count does not match the
    /// size. A tile that disagrees with its own dimensions would draw garbage.
    pub fn new(width: u16, height: u16, cells: Vec<TileCell>) -> Option<Tile> {
        if cells.len() != width as usize * height as usize {
            return None;
        }
        Some(Tile {
            width,
            height,
            cells,
        })
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    pub fn cell(&self, x: u16, y: u16) -> Option<&TileCell> {
        if x >= self.width || y >= self.height {
            return None;
        }
        self.cells
            .get(y as usize * self.width as usize + x as usize)
    }

    /// Build a tile straight from the flat RGB bytes a tile frame carries:
    /// three bytes a pixel, row major. Reading the bytes in place means a
    /// decoded image is never copied into a pixel array first.
    pub fn from_rgb(rgb: &[u8], width: u16, height: u16) -> Option<Tile> {
        let width = width as usize;
        let height = height as usize;
        if width == 0 || height == 0 || rgb.len() != width * height * 3 {
            return None;
        }
        let pixel = |index: usize| {
            let at = index * 3;
            Color::Rgb(rgb[at], rgb[at + 1], rgb[at + 2])
        };
        let rows = height.div_ceil(2);
        let mut cells = Vec::with_capacity(width * rows);
        for row in 0..rows {
            let top = row * 2;
            for x in 0..width {
                let fg = pixel(top * width + x);
                let bg = if top + 1 < height {
                    pixel((top + 1) * width + x)
                } else {
                    Color::Reset
                };
                cells.push(TileCell {
                    ch: '\u{2580}',
                    fg,
                    bg,
                });
            }
        }
        Tile::new(width as u16, rows as u16, cells)
    }

    /// What this tile costs the cache, in bytes.
    pub fn bytes(&self) -> usize {
        self.cells.len() * std::mem::size_of::<TileCell>()
    }

    /// Row by row, for drawing.
    pub fn rows(&self) -> impl Iterator<Item = &[TileCell]> {
        self.cells.chunks(self.width.max(1) as usize)
    }
}

/// Turn an RGB pixel grid into cells: two pixels per cell, upper half and lower
/// half, so a pixel of the image stays square on screen.
///
/// `pixels` is row major and must hold `width * height` entries. An odd height
/// leaves the last row's lower half empty, drawn as a plain upper half block
/// over the terminal's own background.
pub fn half_blocks(pixels: &[[u8; 3]], width: usize, height: usize) -> Option<Tile> {
    if width == 0 || height == 0 || pixels.len() != width * height {
        return None;
    }
    let rows = height.div_ceil(2);
    let mut cells = Vec::with_capacity(width * rows);
    for row in 0..rows {
        let top = row * 2;
        let bottom = top + 1;
        for x in 0..width {
            let upper = pixels[top * width + x];
            let fg = Color::Rgb(upper[0], upper[1], upper[2]);
            if bottom < height {
                let lower = pixels[bottom * width + x];
                cells.push(TileCell {
                    ch: '\u{2580}',
                    fg,
                    bg: Color::Rgb(lower[0], lower[1], lower[2]),
                });
            } else {
                cells.push(TileCell {
                    ch: '\u{2580}',
                    fg,
                    bg: Color::Reset,
                });
            }
        }
    }
    Tile::new(width as u16, rows as u16, cells)
}

/// A cell's colours as ANSI truecolour escapes, for drawing outside ratatui.
fn ansi_colours(cell: &TileCell) -> String {
    let mut out = String::new();
    if let Color::Rgb(r, g, b) = cell.fg {
        out.push_str(&format!("\u{1b}[38;2;{r};{g};{b}m"));
    }
    match cell.bg {
        Color::Rgb(r, g, b) => out.push_str(&format!("\u{1b}[48;2;{r};{g};{b}m")),
        _ => out.push_str("\u{1b}[49m"),
    }
    out
}

/// The tile as ANSI truecolour text, one line a row, reset at the end of every
/// line. For a terminal that is not the TUI: it is how a decoded tile is checked
/// by eye, and how the tile command prints one.
pub fn to_ansi(tile: &Tile) -> String {
    let mut out = String::new();
    for row in tile.rows() {
        for cell in row {
            out.push_str(&ansi_colours(cell));
            out.push(cell.ch);
        }
        out.push_str("\u{1b}[0m\n");
    }
    out
}

/// The tile as one character a cell, by brightness. The shape of a picture
/// survives this, which is what makes it a check: a transposed or stretched
/// decode is visible here when colour cannot be.
pub fn to_plain(tile: &Tile) -> String {
    const RAMP: &[u8] = b" .:-=+*#%@";
    let mut out = String::new();
    for row in tile.rows() {
        for cell in row {
            let luma = |color: Color| match color {
                Color::Rgb(r, g, b) => {
                    (299 * r as u32 + 587 * g as u32 + 114 * b as u32) / 1000
                }
                _ => 0,
            };
            let top = luma(cell.fg);
            let bottom = if matches!(cell.bg, Color::Reset) {
                top
            } else {
                luma(cell.bg)
            };
            let level = ((top + bottom) / 2) as usize * (RAMP.len() - 1) / 255;
            out.push(RAMP[level.min(RAMP.len() - 1)] as char);
        }
        out.push('\n');
    }
    out
}

/// Draw a tile into a buffer at the top left of `area`, clipped to it.
///
/// The tile is written cell by cell rather than through a `Widget` because the
/// thread draws its messages as text lines, and a tile that has to line up with
/// a bubble has to land on exact coordinates. Clipping here is what keeps a
/// tile that arrives for a narrow pane from panicking: a decode sized for the
/// wide layout still draws, it just loses its right edge.
pub fn draw(buf: &mut Buffer, area: Rect, tile: &Tile) {
    draw_from(buf, area, tile, 0);
}

/// Draw a tile into a buffer at the top left of `area`, starting `skip` rows
/// into the picture and clipped to the area.
///
/// A photo taller than the pane it sits in is still a photo: starting a few rows
/// in shows the part the person can actually see, instead of nothing at all
/// where the picture was supposed to be.
pub fn draw_from(buf: &mut Buffer, area: Rect, tile: &Tile, skip: u16) {
    let width = tile.width().min(area.width);
    let height = tile
        .height()
        .saturating_sub(skip)
        .min(area.height);
    for y in 0..height {
        for x in 0..width {
            let Some(source) = tile.cell(x, y + skip) else {
                continue;
            };
            let Some(cell) = buf.cell_mut((area.x + x, area.y + y)) else {
                continue;
            };
            let mut glyph = [0u8; 4];
            cell.set_symbol(source.ch.encode_utf8(&mut glyph));
            cell.set_fg(source.fg);
            cell.set_bg(source.bg);
        }
    }
}

/// The rect a tile of this size needs, centred in `area`, and shrunk to fit when
/// the area is too small for it.
pub fn centred(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// A small LRU of decoded tiles.
///
/// Both caps are the spec's: 24 MB and 64 entries. The clock is a counter rather
/// than wall time, because the only thing that matters is which entry was used
/// least recently, and a counter cannot be fooled by the system clock moving.
pub struct TileCache {
    entries: Vec<Entry>,
    clock: u64,
    max_bytes: usize,
    max_entries: usize,
    bytes: usize,
}

struct Entry {
    key: String,
    tile: Tile,
    used: u64,
}

impl TileCache {
    pub fn new(max_bytes: usize, max_entries: usize) -> TileCache {
        TileCache {
            entries: Vec::new(),
            clock: 0,
            max_bytes,
            max_entries,
            bytes: 0,
        }
    }

    /// The screen's cache: the caps the spec asks for.
    pub fn for_screen() -> TileCache {
        TileCache::new(24 * 1024 * 1024, 64)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Throw every picture away. A device that has been unlinked keeps none of
    /// the account's pictures, in memory or on the screen.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub fn insert(&mut self, key: impl Into<String>, tile: Tile) {
        let key = key.into();
        self.clock += 1;
        let used = self.clock;
        if let Some(existing) = self.entries.iter_mut().find(|entry| entry.key == key) {
            self.bytes = self.bytes.saturating_sub(existing.tile.bytes());
            self.bytes += tile.bytes();
            existing.tile = tile;
            existing.used = used;
        } else {
            self.bytes += tile.bytes();
            self.entries.push(Entry { key, tile, used });
        }
        self.evict();
    }

    /// Look a tile up. A hit counts as a use, which is what keeps a tile that is
    /// on screen from being evicted by one that was decoded later but is off it.
    pub fn get(&mut self, key: &str) -> Option<&Tile> {
        self.clock += 1;
        let used = self.clock;
        let entry = self.entries.iter_mut().find(|entry| entry.key == key)?;
        entry.used = used;
        Some(&entry.tile)
    }

    /// Look a tile up without counting it as a use. Drawing calls this: a frame
    /// is not a reason to reshuffle the order, and a tile on screen is kept by
    /// `retain` anyway.
    pub fn peek(&self, key: &str) -> Option<&Tile> {
        self.entries
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| &entry.tile)
    }

    pub fn remove(&mut self, key: &str) {
        if let Some(index) = self.entries.iter().position(|entry| entry.key == key) {
            let entry = self.entries.remove(index);
            self.bytes = self.bytes.saturating_sub(entry.tile.bytes());
        }
    }

    /// Drop everything that is not in `keep`. Called when a tile has scrolled
    /// more than a screen away: holding it costs memory for nothing, and
    /// decoding it again on the way back is cheaper.
    pub fn retain(&mut self, keep: &HashSet<String>) {
        self.entries.retain(|entry| {
            let keep_it = keep.contains(&entry.key);
            if !keep_it {
                self.bytes = self.bytes.saturating_sub(entry.tile.bytes());
            }
            keep_it
        });
    }

    fn evict(&mut self) {
        while self.entries.len() > self.max_entries || self.bytes > self.max_bytes {
            let Some((index, _)) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.used)
            else {
                return;
            };
            let entry = self.entries.remove(index);
            self.bytes = self.bytes.saturating_sub(entry.tile.bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(r: u8, g: u8, b: u8) -> [u8; 3] {
        [r, g, b]
    }

    fn tile(width: u16, height: u16) -> Tile {
        let cells = vec![
            TileCell {
                ch: 'x',
                fg: Color::Reset,
                bg: Color::Reset,
            };
            width as usize * height as usize
        ];
        Tile::new(width, height, cells).expect("a tile that matches its size")
    }

    #[test]
    fn a_pixel_grid_becomes_half_blocks_with_the_right_colours() {
        let pixels = vec![
            pixel(255, 0, 0),
            pixel(0, 255, 0),
            pixel(0, 0, 255),
            pixel(255, 255, 255),
        ];
        let t = half_blocks(&pixels, 2, 2).expect("2x2 pixels");
        assert_eq!(t.width(), 2);
        assert_eq!(t.height(), 1);
        let first = t.cell(0, 0).expect("cell");
        assert_eq!(first.ch, '\u{2580}');
        assert_eq!(first.fg, Color::Rgb(255, 0, 0));
        assert_eq!(first.bg, Color::Rgb(0, 0, 255));
        let second = t.cell(1, 0).expect("cell");
        assert_eq!(second.fg, Color::Rgb(0, 255, 0));
        assert_eq!(second.bg, Color::Rgb(255, 255, 255));
    }

    #[test]
    fn a_tile_frame_becomes_the_same_cells_as_a_pixel_grid() {
        let pixels = vec![pixel(9, 8, 7), pixel(6, 5, 4), pixel(3, 2, 1)];
        let flat: Vec<u8> = pixels.iter().flatten().copied().collect();
        let from_flat = Tile::from_rgb(&flat, 3, 1).expect("3x1 pixels");
        let from_grid = half_blocks(&pixels, 3, 1).expect("3x1 pixels");
        assert_eq!(from_flat, from_grid, "both routes make the same cells");
    }

    #[test]
    fn a_short_rgb_buffer_is_refused_rather_than_drawn() {
        assert!(Tile::from_rgb(&[0; 8], 3, 1).is_none(), "eight bytes is not three pixels");
        assert!(Tile::from_rgb(&[0; 9], 3, 1).is_some(), "nine bytes is");
        assert!(Tile::from_rgb(&[], 0, 1).is_none());
        assert!(Tile::from_rgb(&[], 1, 0).is_none());
    }

    #[test]
    fn an_odd_height_leaves_the_last_lower_half_empty() {
        let pixels = vec![pixel(1, 2, 3), pixel(4, 5, 6), pixel(7, 8, 9)];
        let t = half_blocks(&pixels, 1, 3).expect("1x3 pixels");
        assert_eq!(t.height(), 2);
        assert_eq!(t.cell(0, 1).expect("cell").bg, Color::Reset);
    }

    #[test]
    fn a_pixel_count_that_does_not_match_the_size_is_refused() {
        let pixels = vec![pixel(0, 0, 0); 5];
        assert!(half_blocks(&pixels, 2, 3).is_none());
        assert!(half_blocks(&[], 0, 0).is_none());
    }

    #[test]
    fn a_tile_that_disagrees_with_its_size_is_refused() {
        assert!(Tile::new(2, 2, Vec::new()).is_none());
        assert!(
            Tile::new(0, 0, Vec::new()).is_some(),
            "an empty tile is fine"
        );
    }

    #[test]
    fn ansi_output_carries_both_colours_and_the_half_block() {
        let pixels = vec![pixel(10, 20, 30), pixel(70, 80, 90)];
        let t = half_blocks(&pixels, 1, 2).expect("1x2 pixels");
        let ansi = to_ansi(&t);
        assert!(ansi.contains("\u{1b}[38;2;10;20;30m"), "{ansi:?}");
        assert!(ansi.contains("\u{1b}[48;2;70;80;90m"), "{ansi:?}");
        assert!(ansi.contains('\u{2580}'), "{ansi:?}");
        assert!(ansi.ends_with("\u{1b}[0m\n"), "{ansi:?}");
    }

    #[test]
    fn plain_output_shows_a_bright_pixel_darker_than_a_dark_one() {
        let bright = half_blocks(&vec![pixel(255, 255, 255)], 1, 1).expect("one pixel");
        let dark = half_blocks(&vec![pixel(0, 0, 0)], 1, 1).expect("one pixel");
        assert_eq!(to_plain(&bright), "@\n", "white is the top of the ramp");
        assert_eq!(to_plain(&dark), " \n", "black is the bottom of the ramp");
        assert_eq!(to_plain(&bright).lines().count(), 1);
    }

    #[test]
    fn drawing_a_tile_lands_its_colours_in_the_right_cells() {
        let pixels = vec![pixel(10, 20, 30), pixel(40, 50, 60), pixel(70, 80, 90), pixel(1, 2, 3)];
        let t = half_blocks(&pixels, 2, 2).expect("2x2 pixels");
        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 4));
        draw(&mut buf, Rect::new(2, 1, 4, 2), &t);
        let first = &buf[(2, 1)];
        assert_eq!(first.symbol(), "\u{2580}");
        assert_eq!(first.fg, Color::Rgb(10, 20, 30));
        assert_eq!(first.bg, Color::Rgb(70, 80, 90));
        let second = &buf[(3, 1)];
        assert_eq!(second.fg, Color::Rgb(40, 50, 60));
        assert_eq!(second.bg, Color::Rgb(1, 2, 3));
        assert_eq!(buf[(0, 0)].symbol(), " ", "nothing outside the tile is touched");
        assert_eq!(buf[(5, 3)].symbol(), " ");
    }

    #[test]
    fn a_tile_wider_than_its_area_is_clipped_not_fatal() {
        let t = tile(4, 2);
        let mut buf = Buffer::empty(Rect::new(0, 0, 5, 3));
        draw(&mut buf, Rect::new(4, 0, 1, 1), &t);
        assert_eq!(buf[(4, 0)].symbol(), "x", "the one visible cell is drawn");
        draw(&mut buf, Rect::new(0, 0, 0, 0), &t);
    }

    #[test]
    fn a_centred_rect_shrinks_to_fit_a_small_area() {
        let area = Rect::new(0, 0, 10, 4);
        let fits = centred(area, 4, 2);
        assert_eq!(fits, Rect::new(3, 1, 4, 2));
        let clipped = centred(area, 40, 20);
        assert_eq!(clipped, Rect::new(0, 0, 10, 4));
    }

    #[test]
    fn the_cache_evicts_the_least_recently_used_entry_by_count() {
        let mut cache = TileCache::new(usize::MAX, 2);
        cache.insert("a", tile(1, 1));
        cache.insert("b", tile(1, 1));
        cache.get("a");
        cache.insert("c", tile(1, 1));
        assert_eq!(cache.len(), 2);
        assert!(cache.get("b").is_none(), "b was the least recently used");
        assert!(cache.get("a").is_some());
        assert!(cache.get("c").is_some());
    }

    #[test]
    fn the_cache_evicts_by_bytes_too() {
        let one = tile(4, 4).bytes();
        let mut cache = TileCache::new(one * 2, 64);
        cache.insert("a", tile(4, 4));
        cache.insert("b", tile(4, 4));
        cache.insert("c", tile(4, 4));
        assert_eq!(cache.len(), 2);
        assert!(cache.bytes() <= one * 2);
        assert!(cache.get("a").is_none());
    }

    #[test]
    fn a_lookup_refreshes_an_entry_so_it_survives_eviction() {
        let mut cache = TileCache::new(usize::MAX, 2);
        cache.insert("a", tile(1, 1));
        cache.insert("b", tile(1, 1));
        assert!(cache.get("a").is_some());
        cache.insert("c", tile(1, 1));
        assert!(cache.get("a").is_some(), "a was touched, so it stays");
        assert!(cache.get("b").is_none());
    }

    fn a_tile_32x24() -> Tile {
        let pixels: Vec<u8> = [10u8, 20, 30].repeat(32 * 24);
        Tile::from_rgb(&pixels, 32, 24).expect("a tile")
    }

    /// The screen's cache is capped at 24 MB and 64 entries, and those caps are
    /// what keeps a thread full of photos from growing the process without a
    /// limit. The budget is checked rather than trusted: a cache that overshoots
    /// by one tile overshoots by every tile after it.
    #[test]
    fn the_cache_stays_inside_its_budget() {
        let mut probe = TileCache::new(64 * 1024 * 1024, 64);
        probe.insert("k", a_tile_32x24());
        let per = probe.bytes();
        assert!(per > 0, "a decoded tile is worth something");

        let budget = per * 4;
        let mut cache = TileCache::new(budget, 64);
        for i in 0..20 {
            cache.insert(format!("k{i}"), a_tile_32x24());
        }
        assert!(
            cache.bytes() <= budget,
            "the cache holds {} bytes against a budget of {budget}",
            cache.bytes()
        );
        assert!(
            cache.peek("k19").is_some(),
            "the tile just inserted is the one kept"
        );
        assert!(
            cache.peek("k0").is_none(),
            "and the one nobody has looked at in a while is gone"
        );

        // The entry cap holds on its own, whatever the bytes say.
        let mut small = TileCache::new(24 * 1024 * 1024, 3);
        for i in 0..10 {
            small.insert(format!("k{i}"), a_tile_32x24());
        }
        assert!(
            small.len() <= 3,
            "the entry cap holds, the cache has {}",
            small.len()
        );
    }

    #[test]
    fn retain_drops_everything_that_is_not_kept() {
        let mut cache = TileCache::new(usize::MAX, 64);
        cache.insert("a", tile(2, 2));
        cache.insert("b", tile(2, 2));
        cache.insert("c", tile(2, 2));
        let keep: HashSet<String> = ["a".to_string(), "c".to_string()].into_iter().collect();
        cache.retain(&keep);
        assert_eq!(cache.len(), 2);
        assert!(cache.get("b").is_none());
        assert_eq!(cache.bytes(), tile(2, 2).bytes() * 2);
    }

    #[test]
    fn the_screen_cache_has_the_specs_caps() {
        let cache = TileCache::for_screen();
        assert_eq!(cache.max_bytes, 24 * 1024 * 1024);
        assert_eq!(cache.max_entries, 64);
        assert!(cache.is_empty());
    }
}
