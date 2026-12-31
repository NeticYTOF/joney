//! The looks: each a paper with its own inks, line, ornament and scenery. The first thirteen are
//! janem's, exactly as they are there, and the last eight are joney's own.
//!
//! A look is a place rather than a set of colours. What it is made of is all here, one block
//! to a look, and adding one is adding a block.

use ratatui::style::Color;

use crate::theme::Token;

pub(crate) const fn hex(value: u32) -> Color {
    Color::Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

/// what people are written in on light paper, each as dark as the others
pub(crate) const INKS: [u32; 8] =
    [0x1f6785, 0x3f702a, 0xa8345a, 0x0b6b63, 0xa33f18, 0x6b46a8, 0x7c5010, 0x4a5a73];
/// and on dark paper, each as light as the others
pub(crate) const GLAZES: [u32; 8] =
    [0xb0d2f0, 0xb8d993, 0xf6c1c9, 0x91dcd0, 0xf8c2b1, 0xd7c8f0, 0xddccaf, 0xc7cfdc];

/// what moves in the empty parts of the window
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    Garden,
    Veins,
    Seigaiha,
    Petals,
    Bamboo,
    Hills,
    Pond,
    Ocean,
    Rainfall,
    Curtains,
    Glow,
    Cracks,
    Mango,
    Ember,
    Doodle,
    Indigo,
    Firefly,
    Chai,
    Jali,
    Kites,
    Marigold,
}

/// the hand a look's lines are drawn in
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stroke {
    /// one even line with soft corners
    Plain,
    /// running stitch
    Stitch,
    /// a fine line set with a stone at each corner
    Inlay,
    /// the two rings round the rim of a plate
    Double,
    /// a brush that presses and lifts
    Brush,
    /// short dashes
    Dash,
    /// a string of beads
    Dots,
    /// a mended crack, never the same width twice
    Seam,
}

/// a whole look
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Look {
    Creme,
    Marble,
    Porcelain,
    Sakura,
    Matcha,
    Dusk,
    #[default]
    Koi,
    Tide,
    Rain,
    Aurora,
    Lagoon,
    Kintsugi,
    Mango,
    Ember,
    Doodle,
    Indigo,
    Firefly,
    Chai,
    Jali,
    Kites,
    Marigold,
}

/// what a look is made of
#[derive(Debug)]
pub struct Recipe {
    pub name: &'static str,
    pub about: &'static str,
    /// whether the paper is light and the ink dark
    pub light: bool,
    pub scene: Scene,
    pub stroke: Stroke,
    /// the ornament beside the name and in the empty places
    pub mark: &'static str,
    pub paper: u32,
    /// text, titles, secondary, quiet
    pub inks: [u32; 4],
    pub accent: u32,
    pub accent_dim: u32,
    /// a line at rest, and a brighter one
    pub lines: [u32; 2],
    /// ok, warn, danger, info, code
    pub signs: [u32; 5],
    /// what the lines and the scenery are coloured with, as a ring
    pub pigments: [u32; 5],
}

const ON_LIGHT: [u32; 5] = [0x2f7337, 0x855200, 0xb3202f, 0x1c6a86, 0x7a3e8e];
const ON_DARK: [u32; 5] = [0x85e1a4, 0xf6c177, 0xff9d9d, 0x8bd5e8, 0xcfe3b0];

impl Look {
    /// every look, light paper first
    pub const ALL: [Self; 21] = [
        Self::Creme,
        Self::Marble,
        Self::Porcelain,
        Self::Sakura,
        Self::Matcha,
        Self::Dusk,
        Self::Koi,
        Self::Tide,
        Self::Rain,
        Self::Aurora,
        Self::Lagoon,
        Self::Kintsugi,
        Self::Mango,
        Self::Ember,
        Self::Doodle,
        Self::Indigo,
        Self::Firefly,
        Self::Chai,
        Self::Jali,
        Self::Kites,
        Self::Marigold,
    ];

    /// the look with this name
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|look| look.name().eq_ignore_ascii_case(name.trim()))
    }

    /// what it is called, in the picker and in the file
    pub const fn name(self) -> &'static str {
        self.recipe().name
    }

    /// the colour a token has in this look before anybody changes it
    pub const fn color(self, token: Token) -> Color {
        let made = self.recipe();
        hex(match token {
            Token::Surface | Token::Canvas | Token::SurfaceAlt | Token::Overlay | Token::MentionBg => {
                return Color::Reset;
            }
            Token::Bg => made.paper,
            Token::Border => made.lines[0],
            Token::BorderFocus => made.lines[1],
            Token::Text => made.inks[0],
            Token::TextStrong | Token::Unread => made.inks[1],
            Token::Muted => made.inks[2],
            Token::Faint => made.inks[3],
            Token::Accent => made.accent,
            Token::AccentDim => made.accent_dim,
            Token::Ok => made.signs[0],
            Token::Warn => made.signs[1],
            Token::Danger => made.signs[2],
            Token::Info => made.signs[3],
            Token::Code => made.signs[4],
        })
    }

    /// what it is made of
    pub const fn recipe(self) -> &'static Recipe {
        match self {
            Self::Creme => &Recipe {
                name: "creme",
                about: "cream paper, cut-paper colours, a garden in a breeze",
                light: true,
                scene: Scene::Garden,
                stroke: Stroke::Stitch,
                mark: "\u{273f}",
                paper: 0xfbf3e0,
                inks: [0x3b2f2a, 0x241a17, 0x6b574c, 0x75604f],
                accent: 0xbb3a22,
                accent_dim: 0xd98a5b,
                lines: [0xd0a467, 0xae7530],
                signs: ON_LIGHT,
                pigments: [0xe4572e, 0xeea220, 0x2a9d8f, 0x3d6fb4, 0xd65a8c],
            },
            Self::Marble => &Recipe {
                name: "marble",
                about: "white marble, and light running down its veins of gold",
                light: true,
                scene: Scene::Veins,
                stroke: Stroke::Inlay,
                mark: "\u{25c6}",
                paper: 0xfbfaf6,
                inks: [0x2e2b28, 0x171513, 0x5f584e, 0x6f6659],
                accent: 0x85590c,
                accent_dim: 0xc9a24a,
                lines: [0xc99f3e, 0xa5761a],
                signs: ON_LIGHT,
                pigments: [0xd4a52a, 0xb8892b, 0xe8c766, 0x9a6c14, 0xcfae5e],
            },
            Self::Porcelain => &Recipe {
                name: "porcelain",
                about: "blue brush on white glaze, waves that never stop",
                light: true,
                scene: Scene::Seigaiha,
                stroke: Stroke::Double,
                mark: "\u{2756}",
                paper: 0xf3f7fc,
                inks: [0x16294d, 0x0b1a38, 0x46597d, 0x566a8e],
                accent: 0x1f4fa8,
                accent_dim: 0x6f93d1,
                lines: [0x86a9de, 0x2f62b0],
                signs: ON_LIGHT,
                pigments: [0x1f4fa8, 0x3f74c9, 0x7ba3e0, 0x2a5cb4, 0x9dbbe8],
            },
            Self::Sakura => &Recipe {
                name: "sakura",
                about: "blush paper, a branch in flower, petals on the wind",
                light: true,
                scene: Scene::Petals,
                stroke: Stroke::Brush,
                mark: "\u{2740}",
                paper: 0xfdf0f2,
                inks: [0x43262f, 0x2a141b, 0x74505c, 0x835c68],
                accent: 0xb02c5c,
                accent_dim: 0xdd86a4,
                lines: [0xdb93a8, 0xb8466f],
                signs: ON_LIGHT,
                pigments: [0xe87fa0, 0xc75b7f, 0xf09ab3, 0xa8657a, 0xe3a0a8],
            },
            Self::Matcha => &Recipe {
                name: "matcha",
                about: "tea-green paper and a stand of bamboo swaying",
                light: true,
                scene: Scene::Bamboo,
                stroke: Stroke::Brush,
                mark: "\u{2767}",
                paper: 0xf1f5e4,
                inks: [0x2b3a24, 0x182312, 0x53654a, 0x5b6c50],
                accent: 0x456b1e,
                accent_dim: 0x93b35f,
                lines: [0x9bb766, 0x567a28],
                signs: ON_LIGHT,
                pigments: [0x6f9a3c, 0x4a7321, 0x93b85a, 0xb98a3e, 0x5d8a4e],
            },
            Self::Dusk => &Recipe {
                name: "dusk",
                about: "a washed sunset, hill behind hill, birds going home",
                light: true,
                scene: Scene::Hills,
                stroke: Stroke::Plain,
                mark: "\u{263c}",
                paper: 0xfdeadb,
                inks: [0x40263a, 0x2a1426, 0x74506a, 0x7d576f],
                accent: 0xa93c2c,
                accent_dim: 0xdd8a6c,
                lines: [0xdb9a78, 0xb75645],
                signs: ON_LIGHT,
                pigments: [0xe8825a, 0xd9638a, 0x9b5fb0, 0x6d5aa8, 0xeda24f],
            },
            Self::Koi => &Recipe {
                name: "koi",
                about: "a green pond, lily pads, and koi that take their time",
                light: false,
                scene: Scene::Pond,
                stroke: Stroke::Plain,
                mark: "\u{25c9}",
                paper: 0x0b211f,
                inks: [0xdcece4, 0xf4fbf6, 0xa3c4b8, 0x8fb3a6],
                accent: 0xff9a5c,
                accent_dim: 0xb8683a,
                lines: [0x24504a, 0x3f8574],
                signs: ON_DARK,
                pigments: [0x2f8f74, 0x58b893, 0xff8a4c, 0x8fd6b8, 0xe8a76a],
            },
            Self::Tide => &Recipe {
                name: "tide",
                about: "a moon over open water, and the swell coming in",
                light: false,
                scene: Scene::Ocean,
                stroke: Stroke::Plain,
                mark: "\u{2248}",
                paper: 0x0a1530,
                inks: [0xdbe6f7, 0xf5f9ff, 0xa4b8da, 0x92a8cd],
                accent: 0x8fd3ff,
                accent_dim: 0x4a7fae,
                lines: [0x2a4076, 0x4a78b8],
                signs: ON_DARK,
                pigments: [0x2b6cb8, 0x4a90d9, 0x7fd0e8, 0xa9dcf5, 0xe9d9a4],
            },
            Self::Rain => &Recipe {
                name: "rain",
                about: "rain on a slate evening, rings where it lands",
                light: false,
                scene: Scene::Rainfall,
                stroke: Stroke::Dash,
                mark: "\u{274d}",
                paper: 0x161c26,
                inks: [0xdbe3ec, 0xf6f9fc, 0xa9b8c8, 0x97a8ba],
                accent: 0xf2b872,
                accent_dim: 0xa97c4a,
                lines: [0x3a4a5e, 0x5f7f9f],
                signs: ON_DARK,
                pigments: [0x5f7f9f, 0x86a8c8, 0xb4cfe6, 0x6d90b2, 0xf2b872],
            },
            Self::Aurora => &Recipe {
                name: "aurora",
                about: "curtains of light over a cold ridge",
                light: false,
                scene: Scene::Curtains,
                stroke: Stroke::Plain,
                mark: "\u{2726}",
                paper: 0x0b1026,
                inks: [0xdfe6f8, 0xf7f9ff, 0xa9b4d8, 0x98a4cb],
                accent: 0x6ff0b4,
                accent_dim: 0x3f9a78,
                lines: [0x2e3968, 0x5a6fc0],
                signs: ON_DARK,
                pigments: [0x3fe0a0, 0x58b7f0, 0xa77bf3, 0xe07bd8, 0x6ff0b4],
            },
            Self::Lagoon => &Recipe {
                name: "lagoon",
                about: "deep water at night, and everything in it glowing",
                light: false,
                scene: Scene::Glow,
                stroke: Stroke::Dots,
                mark: "\u{25cc}",
                paper: 0x04131f,
                inks: [0xd3ecf2, 0xeffcff, 0x93bcc8, 0x82adba],
                accent: 0x4ff2e0,
                accent_dim: 0x2a9a94,
                lines: [0x1b506e, 0x2b8fa8],
                signs: ON_DARK,
                pigments: [0x1fb5c9, 0x4ff2e0, 0x7a8cff, 0xc77bf0, 0x8ff5e6],
            },
            Self::Kintsugi => &Recipe {
                name: "kintsugi",
                about: "black glaze, broken once and mended with gold",
                light: false,
                scene: Scene::Cracks,
                stroke: Stroke::Seam,
                mark: "\u{2727}",
                paper: 0x15131a,
                inks: [0xede6da, 0xfffaf0, 0xbfb4a2, 0xada18e],
                accent: 0xe8b84a,
                accent_dim: 0x96742c,
                lines: [0x463f4a, 0x9a7a3a],
                signs: ON_DARK,
                pigments: [0xe8b84a, 0xf6dc94, 0xc9973a, 0xa8782a, 0xe0a848],
            },
            Self::Mango => &Recipe {
                name: "mango",
                about: "netic going down with the sun, and a dolphin with a mango on its head",
                light: false,
                scene: Scene::Mango,
                stroke: Stroke::Brush,
                mark: "\u{25d3}",
                paper: 0x1f0d2b,
                inks: [0xfbe4dc, 0xfff8f0, 0xd9adb9, 0xc495ac],
                accent: 0xffb52e,
                accent_dim: 0xb8702a,
                lines: [0x5c2a5e, 0xc4517e],
                signs: ON_DARK,
                pigments: [0xff5e7a, 0xff8a3c, 0xffc23c, 0xe0489a, 0x46c8c0],
            },
            Self::Ember => &Recipe {
                name: "ember",
                about: "a low fire and its sparks",
                light: false,
                scene: Scene::Ember,
                stroke: Stroke::Stitch,
                mark: "\u{2734}",
                paper: 0x130c0b,
                inks: [0xf3e6dc, 0xfff8f2, 0xc9b2a5, 0xb39a8c],
                accent: 0xff8a3d,
                accent_dim: 0xa85a2a,
                lines: [0x4a2a1f, 0x9a5530],
                signs: ON_DARK,
                pigments: [0xff7a2e, 0xffc15e, 0xb8361e, 0x5c1d12, 0xff8a3d],
            },
            Self::Doodle => &Recipe {
                name: "doodle",
                about: "little drawings, like the wallpaper you know",
                light: false,
                scene: Scene::Doodle,
                stroke: Stroke::Plain,
                mark: "\u{270e}",
                paper: 0x0b1916,
                inks: [0xe3f1ec, 0xf6fdfa, 0xa5c2b8, 0x8fb0a5],
                accent: 0x35d49a,
                accent_dim: 0x238a66,
                lines: [0x1f463d, 0x3a7f6c],
                signs: ON_DARK,
                pigments: [0x2f6b5b, 0x46a386, 0x7fd9bb, 0xf0c869, 0x35d49a],
            },
            Self::Indigo => &Recipe {
                name: "indigo",
                about: "block-printed cloth",
                light: false,
                scene: Scene::Indigo,
                stroke: Stroke::Double,
                mark: "\u{2766}",
                paper: 0x10143a,
                inks: [0xe7e8f8, 0xf9f9ff, 0xb0b5dc, 0x9da3d0],
                accent: 0xf3c862,
                accent_dim: 0xa38645,
                lines: [0x2f376f, 0x5a68c8],
                signs: ON_DARK,
                pigments: [0x5a68c8, 0x99a5ee, 0xf3c862, 0x232a66, 0xf3c862],
            },
            Self::Firefly => &Recipe {
                name: "firefly",
                about: "long grass on a warm night",
                light: false,
                scene: Scene::Firefly,
                stroke: Stroke::Dots,
                mark: "\u{2605}",
                paper: 0x0d160f,
                inks: [0xe6eedd, 0xf8fcf2, 0xb0c0a4, 0x9aad8d],
                accent: 0xd8ee62,
                accent_dim: 0x8f9f41,
                lines: [0x2a4327, 0x57804a],
                signs: ON_DARK,
                pigments: [0xe2f56c, 0x3d6b38, 0x23422a, 0xfff6b8, 0xd8ee62],
            },
            Self::Chai => &Recipe {
                name: "chai",
                about: "steam off a row of cups",
                light: true,
                scene: Scene::Chai,
                stroke: Stroke::Brush,
                mark: "\u{2668}",
                paper: 0xf3e3cc,
                inks: [0x3d291c, 0x26180f, 0x674b38, 0x6f5340],
                accent: 0x9a4218,
                accent_dim: 0xc98a58,
                lines: [0xc79c6c, 0xa0683a],
                signs: ON_LIGHT,
                pigments: [0xb8693a, 0x8b4a26, 0xfffaf0, 0xd89c62, 0xa1481c],
            },
            Self::Jali => &Recipe {
                name: "jali",
                about: "sun through a stone screen",
                light: true,
                scene: Scene::Jali,
                stroke: Stroke::Inlay,
                mark: "\u{2b22}",
                paper: 0xf8dfd5,
                inks: [0x462630, 0x2c151c, 0x71495a, 0x79505f],
                accent: 0x9f3050,
                accent_dim: 0xd4838f,
                lines: [0xd79a90, 0xb45f68],
                signs: ON_LIGHT,
                pigments: [0xd98a7c, 0xffeccb, 0xc06a68, 0xeab0a0, 0x9f3050],
            },
            Self::Kites => &Recipe {
                name: "kites",
                about: "a windy roof in january",
                light: true,
                scene: Scene::Kites,
                stroke: Stroke::Dash,
                mark: "\u{25c7}",
                paper: 0xdcedfa,
                inks: [0x1b3048, 0x0d1c2e, 0x455f7b, 0x4e6885],
                accent: 0xb03420,
                accent_dim: 0xda7f6c,
                lines: [0x8fb6d6, 0x4f83ae],
                signs: ON_LIGHT,
                pigments: [0xe6503a, 0xf3b52e, 0x35a07c, 0x7452b8, 0xbf3a24],
            },
            Self::Marigold => &Recipe {
                name: "marigold",
                about: "garlands over a doorway",
                light: true,
                scene: Scene::Marigold,
                stroke: Stroke::Dots,
                mark: "\u{2738}",
                paper: 0xfff2cf,
                inks: [0x402c14, 0x281a08, 0x6d5430, 0x765c36],
                accent: 0x9c4607,
                accent_dim: 0xd79444,
                lines: [0xdcae58, 0xb67a1e],
                signs: ON_LIGHT,
                pigments: [0xf28a1c, 0xfbbf2d, 0x5f8d3c, 0xd95f12, 0xa84c08],
            },
        }
    }
}
