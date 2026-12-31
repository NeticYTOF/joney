//! The whole app, drawn with the pretend phone's chats, as text a drawing
//! program can read: one line to a cell, `name x y fg bg glyph`.
//!
//! `cargo run --example screens -- 110x34 "theme:scene" ...` where scene is one of
//! group, chat, welcome, menu, message, themes, emoji, help, confirm, contacts, linking.

use joney_tui::app::{App, Focus};
use joney_tui::popup::{Act, Popup};
use joney_tui::looks::Look;
use joney_tui::theme::Token;
use joney_tui::{demo, ui};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::{Color, Modifier};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (w, h) = args[0].split_once('x').expect("a size like 110x34");
    let (w, h): (u16, u16) = (w.parse().expect("a width"), h.parse().expect("a height"));
    let mut out = String::new();
    for shot in &args[1..] {
        let (theme, scene) = shot.split_once(':').expect("theme:scene");
        let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("a terminal");
        let app = stage(theme, scene, &mut terminal);
        // twice, because the first drawing measures what the second one uses
        for _ in 0..2 {
            terminal.draw(|f| ui::draw(f, &app)).expect("a frame");
        }
        let hex = |c: Color| match c {
            Color::Rgb(r, g, b) => format!("{r:02x}{g:02x}{b:02x}"),
            // the half of a wide character that no terminal is told about
            _ => String::new(),
        };
        // what is left to the terminal's own colours is what joney asks it to make them
        let (paper, text) = (hex(app.theme.paper()), hex(app.theme.color(Token::Text)));
        let buf = terminal.backend().buffer();
        for y in 0..h {
            for x in 0..w {
                let cell = &buf[(x, y)];
                let bold = if cell.modifier.contains(Modifier::BOLD) { "*" } else { "" };
                let or = |color: Color, other: &String| if color == Color::Reset { other.clone() } else { hex(color) };
                let (ink, under) = (or(cell.fg, &text), or(cell.bg, &paper));
                out += &format!("{theme}-{scene} {x} {y} {ink}{bold} {under} {}\n", cell.symbol());
            }
        }
    }
    print!("{out}");
}

fn stage(theme: &str, scene: &str, terminal: &mut Terminal<TestBackend>) -> App {
    let mut app = App::default();
    let mut phone = demo::Phone::new(chrono::Utc::now().timestamp_millis());
    app.theme.wear(Look::named(theme).expect("a theme"));
    app.theme.coarse = std::env::var("COARSE").is_ok();
    app.sheet.replace(app.theme.coarse.then(joney_tui::sheet::Sheet::default));
    app.out = App::startup_commands();
    demo::settle(&mut app, &mut phone, 0);
    if scene == "linking" {
        app.start_linking();
        demo::settle(&mut app, &mut phone, 9_000);
        return app;
    }
    if scene == "welcome" {
        return app;
    }
    let which = usize::from(scene == "chat");
    let jid = app.visible()[which].jid.clone();
    app.open_chat(&jid, None);
    app.focus = Focus::Write;
    demo::settle(&mut app, &mut phone, 0);
    terminal.draw(|f| ui::draw(f, &app)).expect("a frame");
    match scene {
        "menu" => app.act(Act::ChatMenu(jid)),
        "message" => {
            let id = app.open.as_ref().and_then(|o| o.messages.last()).map(|m| m.id.clone()).expect("a message");
            let m = app.message(&id).expect("a message");
            app.popup = Some(Popup::message_menu(m, false));
        }
        "themes" => app.act(Act::Themes),
        "emoji" => app.popup = Some(Popup::emoji(None)),
        "help" => app.popup = Some(Popup::help()),
        "contacts" => app.act(Act::NewChat),
        "confirm" => {
            app.popup = Some(Popup::confirm(
                "Delete this chat?",
                "It goes from this computer and your phone.",
                "Delete it",
                App::startup_commands().remove(0),
            ));
        }
        _ => {}
    }
    demo::settle(&mut app, &mut phone, 0);
    app
}
