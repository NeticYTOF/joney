//! Shoot every card the app draws, into a plain buffer, with no daemon and no
//! session: a fixture app, the client's own renderer, and the frame's text out.
//!
//! Run with: cargo run --example frames -p joney-tui

use joney_tui::app::App;
use joney_tui::shots::shots;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn shoot(app: &App, title: &str, width: u16, height: u16) {
    let backend = TestBackend::new(width, height);
    let mut term = Terminal::new(backend).expect("a test terminal");
    term.draw(|frame| joney_tui::ui::draw(frame, app)).expect("a frame");
    let buffer = term.backend().buffer().clone();
    println!("=== {title} ({width}x{height})");
    for y in 0..height {
        let mut row = String::new();
        for x in 0..width {
            row.push_str(buffer[(x, y)].symbol());
        }
        println!("{}", row.trim_end());
    }
    println!("=== end {title}");
}

fn main() {
    for s in shots() {
        shoot(&s.app, s.name, s.width, s.height);
    }
}
