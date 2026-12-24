//! The themes.
//!
//! A theme says very little: a paper, an ink, an accent, the colour of your own
//! bubbles, and four colours to paint its wallpaper with. [`Skin::of`] works out
//! everything else and moves whatever could not be read, so adding a theme is
//! one line in [`THEMES`] and one function in `wallpaper::scenes`.

use crate::color::{BLACK, Rgb, WHITE};
use crate::scenery::Scene;
use crate::wallpaper::scenes;

pub struct Theme {
    pub name: &'static str,
    /// One line for the theme list.
    pub about: &'static str,
    pub light: bool,
    paper: u32,
    ink: u32,
    accent: u32,
    mine: u32,
    paints: [u32; 4],
    pub wall: Wall,
}

/// What a theme's wallpaper is painted by.
#[derive(Clone, Copy)]
pub enum Wall {
    /// One of joney's own scenes.
    Own(scenes::Scene),
    /// One it shares with janem.
    Living(Scene),
}

#[rustfmt::skip]
macro_rules! theme {
    ($name:ident, $light:expr, $about:expr, $paper:expr, $ink:expr, $accent:expr, $mine:expr, $paints:expr, $wall:expr) => {
        Theme { name: stringify!($name), about: $about, light: $light, paper: $paper, ink: $ink,
                accent: $accent, mine: $mine, paints: $paints, wall: $wall }
    };
}

const DARK: bool = false;
const LIGHT: bool = true;

/// Dark first, then light. The first one is what joney opens with.
#[rustfmt::skip]
pub static THEMES: [Theme; 21] = [
    theme!(koi, DARK, "koi that take their time, and lilies",
        0x0b211f, 0xdcece4, 0xff9a5c, 0x1d5a4d, [0x2f8f74, 0x58b893, 0xff8a4c, 0x8fd6b8], Wall::Living(Scene::Pond)),
    theme!(ember, DARK, "a low fire and its sparks",
        0x130c0b, 0xf3e6dc, 0xff8a3d, 0x59301c, [0xff7a2e, 0xffc15e, 0xb8361e, 0x5c1d12], Wall::Own(scenes::ember)),
    theme!(doodle, DARK, "little drawings, like the wallpaper you know",
        0x0b1916, 0xe3f1ec, 0x35d49a, 0x0f5645, [0x2f6b5b, 0x46a386, 0x7fd9bb, 0xf0c869], Wall::Own(scenes::doodle)),
    theme!(tide, DARK, "a moon over open water",
        0x0a1530, 0xdbe6f7, 0x8fd3ff, 0x1f4a86, [0x2b6cb8, 0x4a90d9, 0x7fd0e8, 0xe9d9a4], Wall::Living(Scene::Ocean)),
    theme!(rain, DARK, "rain on a slate evening",
        0x161c26, 0xdbe3ec, 0xf2b872, 0x36495f, [0x5f7f9f, 0x86a8c8, 0xb4cfe6, 0xf2b872], Wall::Living(Scene::Rainfall)),
    theme!(aurora, DARK, "curtains of light over a cold ridge",
        0x0b1026, 0xdfe6f8, 0x6ff0b4, 0x24486b, [0x3fe0a0, 0x58b7f0, 0xa77bf3, 0xe07bd8], Wall::Living(Scene::Curtains)),
    theme!(lagoon, DARK, "deep water, and everything in it glowing",
        0x04131f, 0xd3ecf2, 0x4ff2e0, 0x0f4a5c, [0x1fb5c9, 0x4ff2e0, 0x7a8cff, 0xc77bf0], Wall::Living(Scene::Glow)),
    theme!(kintsugi, DARK, "black glaze, broken once and mended with gold",
        0x15131a, 0xede6da, 0xe8b84a, 0x4a3d24, [0xe8b84a, 0xf6dc94, 0xc9973a, 0xa8782a], Wall::Living(Scene::Cracks)),
    theme!(indigo, DARK, "block-printed cloth",
        0x10143a, 0xe7e8f8, 0xf3c862, 0x323c8a, [0x5a68c8, 0x99a5ee, 0xf3c862, 0x232a66], Wall::Own(scenes::indigo)),
    theme!(firefly, DARK, "long grass on a warm night",
        0x0d160f, 0xe6eedd, 0xd8ee62, 0x2f4a24, [0xe2f56c, 0x3d6b38, 0x23422a, 0xfff6b8], Wall::Own(scenes::firefly)),
    theme!(mango, DARK, "a dolphin, a mango, and netic in the sunset",
        0x1f0d2b, 0xfbe4dc, 0xffb52e, 0x7a2c5c, [0xff5e7a, 0xff8a3c, 0xffc23c, 0x46c8c0], Wall::Living(Scene::Mango)),
    theme!(creme, LIGHT, "cut-paper flowers in a breeze",
        0xfbf3e0, 0x3b2f2a, 0xbb3a22, 0xf7d5b5, [0xe4572e, 0xeea220, 0x2a9d8f, 0xd65a8c], Wall::Living(Scene::Garden)),
    theme!(marble, LIGHT, "white marble with light in its gold",
        0xfbfaf6, 0x2e2b28, 0x85590c, 0xeed998, [0xd4a52a, 0xb8892b, 0xe8c766, 0x9a6c14], Wall::Living(Scene::Veins)),
    theme!(porcelain, LIGHT, "blue brush on white glaze",
        0xf3f7fc, 0x16294d, 0x1f4fa8, 0xbfd6f6, [0x1f4fa8, 0x3f74c9, 0x7ba3e0, 0x9dbbe8], Wall::Living(Scene::Seigaiha)),
    theme!(sakura, LIGHT, "a branch in flower, petals on the wind",
        0xfdf0f2, 0x43262f, 0xb02c5c, 0xfacddb, [0xe87fa0, 0xc75b7f, 0xf09ab3, 0xa8657a], Wall::Living(Scene::Petals)),
    theme!(matcha, LIGHT, "tea-green paper and swaying bamboo",
        0xf1f5e4, 0x2b3a24, 0x456b1e, 0xd2e4b0, [0x6f9a3c, 0x4a7321, 0x93b85a, 0xb98a3e], Wall::Living(Scene::Bamboo)),
    theme!(dusk, LIGHT, "a washed sunset, birds going home",
        0xfdeadb, 0x40263a, 0xa93c2c, 0xf9c7ab, [0xe8825a, 0xd9638a, 0x9b5fb0, 0xeda24f], Wall::Living(Scene::Hills)),
    theme!(chai, LIGHT, "steam off a row of cups",
        0xf1e0c8, 0x3d291c, 0xa1481c, 0xe5bd90, [0xb8693a, 0x8b4a26, 0xfffaf0, 0xd89c62], Wall::Own(scenes::chai)),
    theme!(jali, LIGHT, "sun through a stone screen",
        0xf8dfd5, 0x462630, 0x9f3050, 0xf3bfb6, [0xd98a7c, 0xffeccb, 0xc06a68, 0xeab0a0], Wall::Own(scenes::jali)),
    theme!(kites, LIGHT, "a windy roof in january",
        0xdcedfa, 0x1b3048, 0xbf3a24, 0xb4d8f4, [0xe6503a, 0xf3b52e, 0x35a07c, 0x7452b8], Wall::Own(scenes::kites)),
    theme!(marigold, LIGHT, "garlands over a doorway",
        0xfff2cf, 0x402c14, 0xa84c08, 0xfcd78c, [0xf28a1c, 0xfbbf2d, 0x5f8d3c, 0xd95f12], Wall::Own(scenes::marigold)),
];

/// Where a theme is in [`THEMES`], by name.
pub fn find(name: &str) -> Option<usize> {
    THEMES.iter().position(|t| t.name.eq_ignore_ascii_case(name.trim()))
}

/// Every colour the interface draws with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Skin {
    pub paper: Rgb,
    /// Behind the chat list and the bars.
    pub side: Rgb,
    /// Popups, chips and fields.
    pub panel: Rgb,
    pub hover: Rgb,
    pub select: Rgb,
    pub line: Rgb,
    pub text: Rgb,
    pub dim: Rgb,
    pub faint: Rgb,
    pub accent: Rgb,
    pub on_accent: Rgb,
    pub theirs: Rgb,
    pub mine: Rgb,
    /// Ticks once somebody has read it.
    pub read: Rgb,
    pub good: Rgb,
    pub warn: Rgb,
    pub bad: Rgb,
    pub paints: [Rgb; 4],
}

impl Skin {
    pub fn of(theme: &Theme) -> Skin {
        let paper = Rgb::hex(theme.paper);
        let ink = Rgb::hex(theme.ink);
        let raw = Rgb::hex(theme.accent);
        let mine = Rgb::hex(theme.mine);
        let (side, panel, theirs) = if theme.light {
            // on nearly white paper a white bubble is no bubble, so there it is a shade darker
            let theirs = paper.to(WHITE, 0.88);
            let theirs = if theirs.against(paper) > 1.08 { theirs } else { paper.to(ink, 0.07) };
            (paper.to(WHITE, 0.5), paper.to(WHITE, 0.72), theirs)
        } else {
            (paper.to(BLACK, 0.22), paper.to(WHITE, 0.07), paper.to(WHITE, 0.11))
        };
        let hover = side.to(ink, 0.07);
        let select = side.to(raw, 0.2);
        let grounds = [side, panel, theirs, mine, hover, select];
        let text = ink.readable_on(&grounds, 7.0);
        let on = |c: u32| Rgb::hex(c).readable_on(&[side, panel, theirs], 4.5);
        Skin {
            paper,
            side,
            panel,
            hover,
            select,
            line: side.to(ink, 0.16),
            text,
            dim: text.to(paper, 0.3).readable_on(&grounds, 4.6),
            faint: text.to(paper, 0.45).readable_on(&[side, panel, hover], 4.5),
            accent: raw.readable_on(&grounds, 4.5),
            on_accent: if BLACK.against(raw) > WHITE.against(raw) { raw.to(BLACK, 0.86) } else { WHITE },
            theirs,
            mine,
            read: Rgb::hex(if theme.light { 0x0b6fb3 } else { 0x6fd0ff }).readable_on(&[mine, side, select], 4.5),
            good: on(if theme.light { 0x2c7a3f } else { 0x7adf9c }),
            warn: on(if theme.light { 0x8a5a00 } else { 0xf5c56b }),
            bad: on(if theme.light { 0xb3262f } else { 0xff8f8f }),
            paints: theme.paints.map(Rgb::hex),
        }
    }

    /// Somewhere between two skins, for one theme melting into the next.
    pub fn between(self, to: Skin, t: f32) -> Skin {
        if t >= 1.0 {
            return to;
        }
        Skin {
            paper: self.paper.to(to.paper, t),
            side: self.side.to(to.side, t),
            panel: self.panel.to(to.panel, t),
            hover: self.hover.to(to.hover, t),
            select: self.select.to(to.select, t),
            line: self.line.to(to.line, t),
            text: self.text.to(to.text, t),
            dim: self.dim.to(to.dim, t),
            faint: self.faint.to(to.faint, t),
            accent: self.accent.to(to.accent, t),
            on_accent: self.on_accent.to(to.on_accent, t),
            theirs: self.theirs.to(to.theirs, t),
            mine: self.mine.to(to.mine, t),
            read: self.read.to(to.read, t),
            good: self.good.to(to.good, t),
            warn: self.warn.to(to.warn, t),
            bad: self.bad.to(to.bad, t),
            paints: std::array::from_fn(|i| self.paints[i].to(to.paints[i], t)),
        }
    }

    /// A person's own colour, always the same one, for their avatar.
    pub fn person(&self, jid: &str) -> Rgb {
        // FNV-1a: small, and the same on every machine and every run
        let hash = jid.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
        let hue = (hash % 12) as f32 / 12.0;
        let dark = self.text.against(BLACK) > self.text.against(WHITE);
        Rgb::hsl(hue, 0.55, if dark { 0.68 } else { 0.42 })
    }

    /// The same colour as words in a bubble or a list.
    pub fn person_ink(&self, jid: &str) -> Rgb {
        self.person(jid).readable_on(&[self.theirs, self.side, self.panel], 4.5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_can_be_read_in_every_theme() {
        let mut wrong = Vec::new();
        for theme in &THEMES {
            let s = Skin::of(theme);
            let mut need = |what: &str, ink: Rgb, on: &[(&str, Rgb)], least: f32| {
                for (where_, ground) in on {
                    let got = ink.against(*ground);
                    if got < least {
                        wrong.push(format!("{}: {what} on {where_} is {got:.2}, wants {least}", theme.name));
                    }
                }
            };
            let words = [("side", s.side), ("panel", s.panel), ("theirs", s.theirs), ("mine", s.mine), ("hover", s.hover), ("select", s.select)];
            need("text", s.text, &words, 7.0);
            need("dim", s.dim, &words, 4.5);
            need("accent", s.accent, &words, 4.5);
            need("faint", s.faint, &words[..2], 4.5);
            need("on accent", s.on_accent, &[("accent", s.accent)], 4.5);
            need("read", s.read, &[("mine", s.mine)], 4.5);
            for tone in [s.good, s.warn, s.bad] {
                need("a signal", tone, &words[..3], 4.5);
            }
            for who in ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"] {
                need("a name", s.person_ink(who), &words[..3], 4.5);
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn bubbles_stand_out_from_the_wallpaper_and_from_each_other() {
        for theme in &THEMES {
            let s = Skin::of(theme);
            assert!(s.mine.against(s.paper) > 1.12, "{} mine {}", theme.name, s.mine.against(s.paper));
            assert!(s.theirs.against(s.paper) > 1.08, "{} theirs {}", theme.name, s.theirs.against(s.paper));
            assert!(s.mine.against(s.theirs) > 1.12, "{} both {}", theme.name, s.mine.against(s.theirs));
        }
    }

    #[test]
    fn every_theme_asked_for_is_here_once_and_koi_is_first() {
        assert_eq!(THEMES[0].name, "koi");
        for name in [
            "creme", "marble", "porcelain", "sakura", "matcha", "dusk", "koi", "tide", "rain", "aurora", "lagoon",
            "kintsugi", "ember", "doodle", "indigo", "firefly", "chai", "jali", "kites", "marigold", "mango",
        ] {
            assert_eq!(THEMES.iter().filter(|t| t.name == name).count(), 1, "{name}");
        }
        assert_eq!(find(" Koi "), Some(0));
        assert_eq!(find("nowhere"), None);
    }
}
