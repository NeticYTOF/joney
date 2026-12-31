//! What a frame costs: drawing it, and how much of it goes to the terminal.
//!
//! `cargo run --release --example speed -- 120x36`

use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;
use std::time::Instant;

use joney_tui::app::App;
use joney_tui::looks::Look;
use joney_tui::{demo, ui};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};

/// A terminal that only counts.
struct Count(Rc<Cell<usize>>);

impl Write for Count {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.set(self.0.get() + bytes.len());
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn main() {
    let size = std::env::args().nth(1).unwrap_or_else(|| "120x36".into());
    let (w, h) = size.split_once('x').expect("a size like 120x36");
    let area = Rect::new(0, 0, w.parse().expect("a width"), h.parse().expect("a height"));
    println!("{:10} {:>8} {:>8} {:>9}", "theme", "mean ms", "worst ms", "KB/frame");
    for look in Look::ALL {
        let mut app = App::default();
        let mut phone = demo::Phone::new(chrono::Utc::now().timestamp_millis());
        app.motion.advance(0.0);
        app.theme.wear(look);
        app.theme.coarse = std::env::var("COARSE").is_ok();
        app.sheet.replace(app.theme.coarse.then(joney_tui::sheet::Sheet::default));
        app.out = App::startup_commands();
        demo::settle(&mut app, &mut phone, 0);
        let jid = app.visible()[0].jid.clone();
        app.open_chat(&jid, None);
        demo::settle(&mut app, &mut phone, 0);
        let count = Rc::new(Cell::new(0));
        let options = TerminalOptions { viewport: Viewport::Fixed(area) };
        let mut terminal = Terminal::with_options(CrosstermBackend::new(Count(count.clone())), options).expect("a terminal");
        let (mut sum, mut worst, mut sent) = (0.0f32, 0.0f32, 0);
        // the first second is a theme melting in; what comes after is what it costs to sit there
        for frame in 0..180 {
            app.motion.advance(1000.0 / 60.0);
            let from = Instant::now();
            terminal.draw(|f| ui::draw(f, &app)).expect("a frame");
            let took = from.elapsed().as_secs_f32() * 1000.0;
            let bytes = count.take();
            if frame >= 90 {
                sum += took;
                worst = worst.max(took);
                sent += bytes;
            }
        }
        println!("{:10} {:>8.2} {worst:>8.2} {:>9.1}", look.name(), sum / 90.0, sent as f32 / 90.0 / 1024.0);
    }
}
