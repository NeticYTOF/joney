//! joney's terminal interface.
//!
//! The UI draws, takes keys, and sends commands to the daemon over a local
//! socket. It has no network code, no database, and no media decoding beyond
//! what a tile needs. That is the whole memory story: the process with the
//! budget is the one with nothing heavy linked into it.

pub mod app;
pub mod ipc;
pub mod ui;

use std::io::Write;

use crossterm::event::{Event as TermEvent, EventStream};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use futures_util::StreamExt;
use joney_protocol::Command;
use tokio::sync::mpsc;

use crate::app::{App, Focus, Outcome};
use crate::ipc::{Conn, Incoming};

/// Run the UI until the user quits. The daemon must already be listening.
pub async fn run(socket: String) -> anyhow::Result<()> {
    let conn = Conn::connect(&socket).await.map_err(|e| {
        anyhow::anyhow!("could not reach the joney daemon on {socket}: {e}")
    })?;
    let mut client = conn.into_client();

    for command in App::startup_commands() {
        client.send(command).await;
    }

    let mut app = App::default();
    let (key_tx, mut key_rx) = mpsc::channel::<TermEvent>(256);
    tokio::spawn(async move {
        let mut stream = EventStream::new();
        while let Some(Ok(event)) = stream.next().await {
            if key_tx.send(event).await.is_err() {
                break;
            }
        }
    });

    let mut terminal = setup_terminal()?;
    let result = loop {
        terminal.draw(|frame| ui::draw(frame, &app))?;

        tokio::select! {
            Some(event) = client.recv() => {
                match event {
                    Incoming::Reply(reply) => app.on_reply(reply),
                    Incoming::Push(push) => app.on_event(push.event),
                }
            }
            Some(key) = key_rx.recv() => {
                if let Some(outcome) = handle_key(&mut app, key) {
                    match outcome {
                        Outcome::Send(command) => { client.send(command).await; }
                        Outcome::Quit => break Ok(()),
                        Outcome::None => {}
                    }
                }
            }
        }

        if app.quit {
            break Ok(());
        }
    };

    restore_terminal()?;
    result
}

fn setup_terminal() -> anyhow::Result<ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = std::io::stdout();
    crossterm::execute!(
        stdout,
        crossterm::terminal::EnterAlternateScreen,
        crossterm::event::EnableBracketedPaste
    )?;
    let backend = ratatui::backend::CrosstermBackend::new(stdout);
    let mut terminal = ratatui::Terminal::new(backend)?;
    terminal.clear()?;
    Ok(terminal)
}

fn restore_terminal() -> anyhow::Result<()> {
    disable_raw_mode()?;
    let mut stdout = std::io::stdout();
    crossterm::execute!(
        stdout,
        crossterm::terminal::LeaveAlternateScreen,
        crossterm::event::DisableBracketedPaste
    )?;
    stdout.flush()?;
    Ok(())
}

/// One key, applied. `None` means the key was not ours.
fn handle_key(app: &mut App, event: TermEvent) -> Option<Outcome> {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let TermEvent::Key(KeyEvent {
        code, modifiers, kind, ..
    }) = event
    else {
        return None;
    };
    if kind == crossterm::event::KeyEventKind::Release {
        return None;
    }
    let ctrl = modifiers.contains(KeyModifiers::CONTROL);

    let outcome = match code {
        KeyCode::Char('q') if ctrl => Outcome::Quit,
        KeyCode::Char('c') if ctrl && app.focus != Focus::Composer => Outcome::Quit,
        KeyCode::Char('j') if ctrl && app.focus == Focus::Composer => {
            app.composer.push('\n');
            Outcome::None
        }
        KeyCode::Char(c) if !ctrl => app.on_char(c),
        KeyCode::Backspace => app.on_backspace(),
        KeyCode::Enter => app.on_enter(),
        KeyCode::Esc => app.on_escape(),
        KeyCode::Down => app.on_down(),
        KeyCode::Up => app.on_up(),
        KeyCode::PageUp => app.on_load_older(),
        KeyCode::Char('r') if ctrl => app.on_mark_read(),
        _ => return None,
    };
    Some(outcome)
}

/// A quiet helper for the daemon's `Subscribe` handshake in tests.
pub fn subscribe() -> Command {
    Command::Subscribe
}

/// Re-export so the binary can name the event type without another import.
pub use joney_protocol::Event as DaemonEvent;
