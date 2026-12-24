//! Every wallpaper, as text a drawing program can read: one line to a cell,
//! `theme x y fg bg glyph`.
//!
//! `cargo run --release --example wallpapers -- 90x32 50 [name]`

use joney_tui::themes::{Skin, THEMES, Wall};
use joney_tui::{scenery, wallpaper};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (w, h) = args[0].split_once('x').expect("a size like 90x32");
    let area = Rect::new(0, 0, w.parse().expect("a width"), h.parse().expect("a height"));
    let time: f32 = args[1].parse().expect("seconds");
    let hex = |c: Color| match c {
        Color::Rgb(r, g, b) => format!("{r:02x}{g:02x}{b:02x}"),
        _ => "ff00ff".into(),
    };
    wallpaper::assume_octants(true);
    let mut out = String::new();
    for theme in THEMES.iter().filter(|t| args.get(2).is_none_or(|n| n == t.name)) {
        let mut buf = Buffer::empty(area);
        let skin = Skin::of(theme);
        match theme.wall {
            Wall::Own(scene) => wallpaper::paint(&mut buf, area, scene, &skin, time, 1.0),
            Wall::Living(scene) => {
                let (paper, seconds) = (skin.paper, time);
                let frame = scenery::Frame { scene, paper, coarse: false, page: Rect::ZERO, words: &[], seconds, shown: 1.0, clock: None };
                scenery::World::default().draw(&mut buf, area, &frame);
            }
        }
        for y in 0..area.height {
            for x in 0..area.width {
                let cell = &buf[(x, y)];
                out += &format!("{} {x} {y} {} {} {}\n", theme.name, hex(cell.fg), hex(cell.bg), cell.symbol());
            }
        }
    }
    print!("{out}");
}
