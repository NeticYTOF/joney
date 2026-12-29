//! Photos and the QR code. A photo is read and shrunk on a thread of its own and
//! kept only at the size it is shown, two pixels to a cell.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::color::Rgb;

/// How many photos are kept. At the largest size shown this is about 2 MB.
const KEPT: usize = 40;

#[derive(Debug)]
pub struct Picture {
    pub columns: u16,
    pub rows: u16,
    /// From the top left, two to a cell down.
    pixels: Vec<Rgb>,
}

impl Picture {
    /// The upper and lower half of a cell.
    pub fn cell(&self, column: u16, row: u16) -> (Rgb, Rgb) {
        let at = |y: usize| self.pixels[y * usize::from(self.columns) + usize::from(column)];
        (at(usize::from(row) * 2), at(usize::from(row) * 2 + 1))
    }

    fn read(path: &str, most: (u16, u16)) -> Option<Picture> {
        let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
        // a picture somebody sent is not trusted to be a sensible size
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(12_000);
        limits.max_image_height = Some(12_000);
        limits.max_alloc = Some(160 << 20);
        reader.limits(limits);
        let small = reader.decode().ok()?.thumbnail(most.0.into(), u32::from(most.1) * 2).to_rgb8();
        let (columns, tall) = (small.width() as u16, small.height() as u16);
        let rows = tall / 2;
        if columns == 0 || rows == 0 {
            return None;
        }
        let pixels = small.pixels().take(usize::from(columns) * usize::from(rows) * 2);
        Some(Picture { columns, rows, pixels: pixels.map(|p| Rgb(p[0].into(), p[1].into(), p[2].into())).collect() })
    }
}

type Wanted = (String, (u16, u16));

enum State {
    Coming,
    Here(Rc<Picture>, u64),
    Unreadable,
}

/// The photos there are, and the thread that reads them.
#[derive(Default)]
pub struct Pictures {
    known: HashMap<Wanted, State>,
    worker: Option<(Sender<Wanted>, Receiver<(Wanted, Option<Picture>)>)>,
    clock: u64,
}

impl Pictures {
    /// A photo, when it is ready. Asking is what sends for it.
    pub fn get(&mut self, path: &str, most: (u16, u16)) -> Option<Rc<Picture>> {
        self.clock += 1;
        let key = (path.to_owned(), most);
        match self.known.get_mut(&key) {
            Some(State::Here(picture, used)) => {
                *used = self.clock;
                return Some(picture.clone());
            }
            Some(_) => return None,
            None => {}
        }
        let (ask, _) = self.worker.get_or_insert_with(|| {
            let (ask, asked) = channel::<Wanted>();
            let (tell, told) = channel();
            std::thread::spawn(move || {
                while let Ok(wanted) = asked.recv() {
                    let picture = Picture::read(&wanted.0, wanted.1);
                    if tell.send((wanted, picture)).is_err() {
                        break;
                    }
                }
            });
            (ask, told)
        });
        if ask.send(key.clone()).is_ok() {
            self.known.insert(key, State::Coming);
        }
        None
    }

    /// Take in what has been read. True when there is something new to show.
    pub fn collect(&mut self) -> bool {
        let Some((_, told)) = &self.worker else { return false };
        let mut any = false;
        while let Ok((key, picture)) = told.try_recv() {
            let state = picture.map_or(State::Unreadable, |p| State::Here(Rc::new(p), self.clock));
            self.known.insert(key, state);
            any = true;
        }
        let mut used: Vec<u64> = self.known.values().filter_map(|s| if let State::Here(_, at) = s { Some(*at) } else { None }).collect();
        if used.len() > KEPT {
            used.sort_unstable();
            let oldest = used[used.len() - KEPT];
            self.known.retain(|_, s| !matches!(s, State::Here(_, at) if *at < oldest));
        }
        any
    }

    pub fn waiting(&self) -> bool {
        self.known.values().any(|s| matches!(s, State::Coming))
    }
}

/// A QR code as the squares it is made of, so it can be drawn at exactly one
/// size and still be scanned.
#[derive(Debug, Clone, PartialEq)]
pub struct Qr {
    pub side: usize,
    dark: Vec<bool>,
}

impl Qr {
    pub fn dark(&self, x: usize, y: usize) -> bool {
        x < self.side && y < self.side && self.dark[y * self.side + x]
    }

    /// The same squares, from a code encoded here rather than from a picture of one.
    pub fn from_matrix(matrix: &crate::qr::Matrix) -> Qr {
        let side = matrix.width;
        let dark = (0..side * side).map(|i| matrix.get(i % side, i / side)).collect();
        Qr { side, dark }
    }

    pub fn read(png: &[u8]) -> Option<Qr> {
        let image = image::load_from_memory(png).ok()?.to_luma_alpha8();
        let dark = |x: u32, y: u32| {
            let p = image.get_pixel(x, y);
            p[0] < 128 && p[1] > 128
        };
        let (w, h) = image.dimensions();
        let all = || (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|(x, y)| dark(*x, *y));
        let (left, top) = (all().map(|p| p.0).min()?, all().map(|p| p.1).min()?);
        let right = all().map(|p| p.0).max()?;
        // the top edge of the corner mark is seven squares long
        let run = (left..w).take_while(|x| dark(*x, top)).count() as f32;
        let across = (right - left + 1) as f32;
        let side = (across / (run / 7.0)).round() as usize;
        // a code is always 21 squares and then some number of fours
        if !(21..=177).contains(&side) || side % 4 != 1 {
            return None;
        }
        let step = across / side as f32;
        let middle = |from: u32, i: usize, most: u32| (from + ((i as f32 + 0.5) * step) as u32).min(most - 1);
        let dark = (0..side * side).map(|i| dark(middle(left, i % side, w), middle(top, i / side, h))).collect();
        Some(Qr { side, dark })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(image: &image::RgbImage) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_qr_is_read_back_square_for_square() {
        // made up, but with the corner mark every real one has
        let side = 25usize;
        let truth = |x: usize, y: usize| {
            if x < 7 && y < 7 {
                return x == 0 || x == 6 || y == 0 || y == 6 || ((2..5).contains(&x) && (2..5).contains(&y));
            }
            if x == 7 && y == 0 { return false }
            (x * 7 + y * 13 + x * y) % 3 == 0 || (x == side - 1 && y == 3)
        };
        for scale in [4u32, 8] {
            let size = (side as u32 + 8) * scale;
            let image = image::RgbImage::from_fn(size, size, |x, y| {
                let (x, y) = ((x / scale) as i32 - 4, (y / scale) as i32 - 4);
                let inside = (0..side as i32).contains(&x) && (0..side as i32).contains(&y);
                image::Rgb([if inside && truth(x as usize, y as usize) { 0 } else { 255 }; 3])
            });
            let qr = Qr::read(&png(&image)).expect("a code");
            assert_eq!(qr.side, side);
            assert!((0..side).all(|y| (0..side).all(|x| qr.dark(x, y) == truth(x, y))));
        }
    }

    #[test]
    fn what_is_not_a_qr_is_not_guessed_at() {
        assert!(Qr::read(b"not a picture").is_none());
        assert!(Qr::read(&png(&image::RgbImage::from_pixel(40, 40, image::Rgb([255; 3])))).is_none());
    }

    #[test]
    fn a_photo_is_kept_at_the_size_it_is_shown() {
        let path = std::env::temp_dir().join(format!("joney-photo-{}.png", std::process::id()));
        std::fs::write(&path, png(&image::RgbImage::from_pixel(400, 200, image::Rgb([200, 10, 10])))).unwrap();
        let picture = Picture::read(path.to_str().unwrap(), (40, 12)).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!((picture.columns, picture.rows), (40, 10));
        assert_eq!(picture.cell(3, 3).0, Rgb(200.0, 10.0, 10.0));
    }
}
