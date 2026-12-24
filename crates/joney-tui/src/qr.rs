//! A QR code as text: one module per column, two modules per cell row.
//!
//! A terminal cell is about twice as tall as it is wide, so a module drawn as a
//! whole cell comes out a tall rectangle and scanners struggle. Drawing two
//! modules in one cell, one in the upper half block and one in the lower, gives
//! a module that is square on screen. That is the whole trick (ui-spec 10.2).

use qrcode::QrCode;

/// A quiet zone of four modules, which is what the QR spec asks for and what a
/// phone camera needs to find the code at all.
const QUIET: usize = 4;

/// One encoded code, as a grid of dark and light modules.
pub struct Matrix {
    pub width: usize,
    dark: Vec<bool>,
}

impl Matrix {
    /// Encode `text`. `None` means it did not fit or was not encodable, and the
    /// screen says so rather than drawing a wrong code.
    pub fn encode(text: &str) -> Option<Matrix> {
        let code = QrCode::new(text.as_bytes()).ok()?;
        let width = code.width();
        let dark = code
            .to_colors()
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect();
        Some(Matrix { width, dark })
    }

    /// Is the module at `x`, `y` dark? Out of range is light, which is what the
    /// quiet zone is.
    pub fn get(&self, x: usize, y: usize) -> bool {
        if x >= self.width || y >= self.width {
            return false;
        }
        self.dark[y * self.width + x]
    }

    /// The code as cell rows: `ceil((width + 2*quiet) / 2)` strings of
    /// `width + 2*quiet` characters, each one of `█ ▀ ▄ ` and a space.
    pub fn rows(&self) -> Vec<String> {
        let span = self.width + QUIET * 2;
        let cell_rows = span.div_ceil(2);
        let mut out = Vec::with_capacity(cell_rows);
        for row in 0..cell_rows {
            let mut line = String::with_capacity(span);
            for col in 0..span {
                let x = col as isize - QUIET as isize;
                let top = row * 2;
                let upper = self.get_signed(x, top as isize - QUIET as isize);
                let lower = self.get_signed(x, (top + 1) as isize - QUIET as isize);
                line.push(match (upper, lower) {
                    (true, true) => '\u{2588}',
                    (true, false) => '\u{2580}',
                    (false, true) => '\u{2584}',
                    (false, false) => ' ',
                });
            }
            out.push(line);
        }
        out
    }

    fn get_signed(&self, x: isize, y: isize) -> bool {
        if x < 0 || y < 0 {
            return false;
        }
        self.get(x as usize, y as usize)
    }

    /// How many cell rows the code takes, quiet zone included.
    pub fn cell_rows(&self) -> usize {
        (self.width + QUIET * 2).div_ceil(2)
    }

    /// How many cells wide it is, quiet zone included.
    pub fn cell_cols(&self) -> usize {
        self.width + QUIET * 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_string_encodes_to_a_square_grid() {
        let m = Matrix::encode("hello").expect("encodes");
        // QR versions are 21, 25, 29, ... modules a side.
        assert_eq!((m.width - 21) % 4, 0, "width {} is not a QR version", m.width);
        assert_eq!(m.dark.len(), m.width * m.width);
    }

    #[test]
    fn the_rows_are_two_modules_tall_and_wide_enough_for_the_quiet_zone() {
        let m = Matrix::encode("hello").expect("encodes");
        let rows = m.rows();
        assert_eq!(rows.len(), m.cell_rows());
        assert_eq!(m.cell_rows(), (m.width + 8).div_ceil(2));
        for row in &rows {
            assert_eq!(row.chars().count(), m.cell_cols());
            assert!(row.chars().all(|c| matches!(c, '\u{2588}' | '\u{2580}' | '\u{2584}' | ' ')));
        }
    }

    #[test]
    fn the_first_and_last_rows_are_quiet_zone_only() {
        let m = Matrix::encode("hello").expect("encodes");
        let rows = m.rows();
        assert!(rows[0].chars().all(|c| c == ' '));
        assert!(rows[rows.len() - 1].chars().all(|c| c == ' '));
    }

    #[test]
    fn the_finder_pattern_shows_up_where_it_should() {
        // The top left finder is a 7x7 dark ring with a dark 3x3 core, four
        // modules in from the quiet zone. If the mapping is off by a row or a
        // column this fails, which is the point.
        let m = Matrix::encode("hello").expect("encodes");
        assert!(m.get(0, 0) && m.get(6, 0) && m.get(0, 6) && m.get(6, 6));
        // A dark 7x7 ring, a light gap, and a dark 3x3 core.
        assert!(m.get(1, 1) == false && m.get(1, 5) == false);
        assert!(m.get(2, 2) && m.get(3, 3) && m.get(4, 4));
        assert!(!m.get(5, 5));
    }

    #[test]
    fn a_long_string_still_encodes() {
        let long = "2@".to_string() + &"x".repeat(300);
        let m = Matrix::encode(&long).expect("encodes");
        assert!(m.width > 21);
    }
}
