//! Colour as three numbers, and the few sums the rest of the interface does with it.

use ratatui::style::Color;

/// A colour, each part from 0 to 255. Fractions are kept so that slow fades do
/// not step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb(pub f32, pub f32, pub f32);

pub const WHITE: Rgb = Rgb(255.0, 255.0, 255.0);
pub const BLACK: Rgb = Rgb(0.0, 0.0, 0.0);

impl Rgb {
    pub const fn hex(v: u32) -> Rgb {
        Rgb(((v >> 16) & 0xff) as f32, ((v >> 8) & 0xff) as f32, (v & 0xff) as f32)
    }

    /// Step `t` of the way towards another colour.
    pub fn to(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        Rgb(
            self.0 + (other.0 - self.0) * t,
            self.1 + (other.1 - self.1) * t,
            self.2 + (other.2 - self.2) * t,
        )
    }

    /// Relative luminance, as WCAG defines it.
    fn luminance(self) -> f32 {
        let lin = |v: f32| {
            let v = v / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(self.0) + 0.7152 * lin(self.1) + 0.0722 * lin(self.2)
    }

    /// WCAG contrast ratio, 1 to 21.
    pub fn against(self, other: Rgb) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// This colour, pushed towards black or white only as far as it takes to be
    /// read on every one of `grounds`.
    pub fn readable_on(self, grounds: &[Rgb], ratio: f32) -> Rgb {
        let worst = |c: Rgb| grounds.iter().map(|g| c.against(*g)).fold(f32::MAX, f32::min);
        let pole = if worst(WHITE) > worst(BLACK) { WHITE } else { BLACK };
        (0..=20)
            .map(|step| self.to(pole, step as f32 / 20.0))
            .find(|c| worst(*c) >= ratio)
            .unwrap_or(pole)
    }

    /// Hue in turns, saturation and lightness from 0 to 1.
    pub fn hsl(h: f32, s: f32, l: f32) -> Rgb {
        let reach = s * l.min(1.0 - l);
        let part = |n: f32| {
            let k = (n + h.rem_euclid(1.0) * 12.0) % 12.0;
            (l - reach * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)) * 255.0
        };
        Rgb(part(0.0), part(8.0), part(4.0))
    }
}

impl From<Rgb> for Color {
    fn from(c: Rgb) -> Color {
        let byte = |v: f32| v.round().clamp(0.0, 255.0) as u8;
        Color::Rgb(byte(c.0), byte(c.1), byte(c.2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_runs_from_one_to_twenty_one() {
        assert!((WHITE.against(BLACK) - 21.0).abs() < 0.01);
        assert!((WHITE.against(WHITE) - 1.0).abs() < 0.01);
    }

    #[test]
    fn a_colour_is_only_moved_when_it_has_to_be() {
        let fine = Rgb::hex(0xffffff);
        assert_eq!(fine.readable_on(&[BLACK], 4.5), fine);
        let grey = Rgb::hex(0x333333).readable_on(&[BLACK], 4.5);
        assert!(grey.against(BLACK) >= 4.5);
    }

    #[test]
    fn hsl_finds_the_primaries() {
        assert_eq!(Color::from(Rgb::hsl(0.0, 1.0, 0.5)), Color::Rgb(255, 0, 0));
        assert_eq!(Color::from(Rgb::hsl(1.0 / 3.0, 1.0, 0.5)), Color::Rgb(0, 255, 0));
    }
}
