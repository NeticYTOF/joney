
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

/// Run the UI until the user quits, connecting first. The daemon must already
/// be listening.
pub async fn run(socket: String) -> anyhow::Result<()> {
    let conn = Conn::connect(&socket).await.map_err(|e| {
        anyhow::anyhow!("could not reach the joney daemon on {socket}: {e}")
    })?;
    run_with(conn).await
}

/// Run the UI on a connection that is already open.
///
/// The binary probes the daemon and then hands the *same* connection over. A
/// probe that closed and reopened would race a named-pipe server that keeps one
/// instance ready, and "all pipe instances are busy" is a confusing way to
/// greet someone.
/// When the process started, so the first frame can be timed without a profiler.
/// The binary marks it at the top of `main`; a library used any other way simply
/// has no start to measure from, and reports nothing.
static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Say that the process is starting, for the first-frame number in
/// `docs/roadmap.md`. Called once, as early as the binary can call it.
pub fn mark_start() {
    let _ = STARTED.set(std::time::Instant::now());
}

pub async fn run_with(conn: Conn) -> anyhow::Result<()> {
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
    let mut first_frame = true;
    let result = loop {
        terminal.draw(|frame| ui::draw(frame, &app))?;
        if first_frame {
            first_frame = false;
            // Off unless asked for: the number exists so it can be measured, not
            // so it can be printed at someone using the client.
            if let Some(started) = STARTED.get()
                && std::env::var_os("JONEY_FIRST_FRAME").is_some()
            {
                eprintln!("first frame after {} ms", started.elapsed().as_millis());
            }
        }
        // Drawing can ask for a picture it does not have yet, and a frame is the
        // only thing that knows how big the thread is.
        app.after_draw();
        for command in app.drain_pending() {
            client.send(command).await;
        }

        tokio::select! {
            Some(event) = client.recv() => {
                match event {
                    Incoming::Reply(reply) => {
                        app.on_reply(reply);
                        for command in app.drain_pending() {
                            client.send(command).await;
                        }
                    }
                    Incoming::Push(push) => app.on_event(push.event),
                }
            }
            Some(key) = key_rx.recv() => {
                if let Some(outcome) = handle_key(&mut app, key) {
                    match outcome {
                        Outcome::Send(command) => { client.send(command).await; }
                        Outcome::Copy(text) => {
                            // OSC 52: the terminal copies it, this program never
                            // sees the clipboard, and nothing leaves the machine.
                            use std::io::Write;
                            let mut out = std::io::stdout();
                            let _ = out.write_all(
                                crate::actions::clipboard_sequence(&text).as_bytes(),
                            );
                            let _ = out.flush();
                        }
                        Outcome::Quit => {
                            // Words typed and not sent are kept with the chat they
                            // were written in: quitting is not deleting. The typing
                            // notice goes with the box, though. The draft is a
                            // command like any other, so it is sent before the loop
                            // ends rather than left in the outbox.
                            app.quitting();
                            for command in app.drain_pending() {
                                client.send(command).await;
                            }
                            break Ok(());
                        }
                        Outcome::None => {}
                    }
                }
            }
            // A pairing screen carries a countdown, so it has to redraw itself
            // to count, and an expired code has to be replaced. A toast carries
            // a moment too, and nothing else may arrive to redraw the frame, so
            // the app says how long the loop may sleep rather than the loop
            // guessing: a note that goes after four seconds cannot wait for the
            // next message. The rest of the time a frame only changes when
            // something arrives, and the sleep is long enough to be nothing.
            _ = tokio::time::sleep(app.idle_wait()) => {
                app.tick();
                for command in app.drain_pending() {
                    client.send(command).await;
                }
            }
        }

        if app.quit {
            app.quitting();
            for command in app.drain_pending() {
                client.send(command).await;
            }
            break Ok(());
        }
    };

    restore_terminal()?;
    result
}

/// Windows consoles default to a legacy code page, which turns every glyph in
/// the spec's set (●, ▸, ☎, ✓) into a question mark. The output and input code
/// pages are set to UTF-8 before the first frame is drawn.
#[cfg(windows)]
fn use_utf8_console() {
    unsafe extern "system" {
        fn SetConsoleOutputCP(code_page: u32) -> i32;
        fn SetConsoleCP(code_page: u32) -> i32;
    }
    // SAFETY: both calls take an integer and have no other precondition.
    unsafe {
        SetConsoleOutputCP(65001);
        SetConsoleCP(65001);
    }
}

#[cfg(not(windows))]
fn use_utf8_console() {}

fn setup_terminal() -> anyhow::Result<ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>> {
    use_utf8_console();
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
    // A paste is not a key, but it arrives on the same stream and only the box
    // can take it, so it is handled here rather than in the loop.
    if let TermEvent::Paste(text) = event {
        return Some(app.on_paste(&text));
    }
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

    // Pairing owns the keyboard while it is on screen: nothing behind it is
    // usable until a device is linked (ui-spec 10.2).
    if app.pairing.is_some() {
        let outcome = match code {
            KeyCode::Esc => {
                // A half typed number is cleared first: escape is how the number
                // is given up, and the screen is still the way in.
                let typing = app
                    .pairing
                    .as_ref()
                    .map(|screen| !screen.phone_entry.is_empty())
                    .unwrap_or(false);
                if typing {
                    if let Some(screen) = &mut app.pairing {
                        screen.phone_entry.clear();
                    }
                    app.status = String::from("pairing cancelled");
                    return Some(Outcome::None);
                }
                app.pairing = None;
                app.status = String::from("pairing cancelled");
                Outcome::None
            }
            KeyCode::Char('r') if !ctrl => {
                app.status = String::from("getting a code…");
                Outcome::Send(Command::AccountLoginQr {
                    device_id: String::new(),
                })
            }
            // The other way in, the one WhatsApp Web also has: type the number
            // and the daemon asks for a code to enter on the phone. The daemon
            // answers with the reason when the session cannot do it, which is
            // better than a key that says it needs something it may already have.
            KeyCode::Char('p') if !ctrl => {
                if let Some(screen) = &mut app.pairing {
                    screen.phone_entry.clear();
                }
                app.status = String::from("type the number on your phone, then enter");
                Outcome::None
            }
            KeyCode::Backspace if !ctrl => {
                if let Some(screen) = &mut app.pairing {
                    screen.phone_entry.pop();
                }
                Outcome::None
            }
            KeyCode::Char(digit) if !ctrl && digit.is_ascii_digit() => {
                if let Some(screen) = &mut app.pairing
                    && screen.phone_entry.chars().count() < 20
                {
                    screen.phone_entry.push(digit);
                }
                Outcome::None
            }
            KeyCode::Enter if !ctrl => {
                let phone = app
                    .pairing
                    .as_ref()
                    .map(|screen| screen.phone_entry.clone())
                    .unwrap_or_default();
                if phone.chars().filter(|c| c.is_ascii_digit()).count() < 8 {
                    app.status = String::from("that is not a whole number yet");
                    return Some(Outcome::None);
                }
                app.status = String::from("asking for a code…");
                Outcome::Send(Command::AccountLoginCode {
                    device_id: String::new(),
                    phone,
                })
            }
            _ => Outcome::None,
        };
        return Some(outcome);
    }
    // The starred list owns the keyboard while it is up: move, unstar, open,
    // close.
    if let Some(list) = &mut app.starred {
        let mut open: Option<(String, String, String, joney_protocol::Timestamp)> = None;
        let mut close = false;
        let mut unstar: Option<(String, String)> = None;
        match code {
            KeyCode::Esc | KeyCode::Char('s') if !ctrl => close = true,
            KeyCode::Up => list.up(),
            KeyCode::Down => list.down(),
            KeyCode::Enter => {
                if let Some(hit) = list.selected_hit() {
                    open = Some((
                        hit.chat_jid.clone(),
                        hit.chat_name.clone(),
                        hit.message.id.clone(),
                        hit.message.ts,
                    ));
                    close = true;
                }
            }
            KeyCode::Char('u') => {
                if let Some(hit) = list.selected_hit() {
                    unstar = Some((hit.chat_jid.clone(), hit.message.id.clone()));
                }
            }
            _ => {}
        }
        if close {
            app.starred = None;
        }
        if let Some((chat_jid, message_id)) = unstar {
            // The row stays where it is until the store answers. Dropping it on
            // the keypress would show a change the store had not made, and if
            // the change failed the list would be missing a message that is
            // still starred.
            if let Some(list) = &mut app.starred {
                list.pending = Some(message_id.clone());
            }
            return Some(Outcome::Send(Command::Star {
                chat_jid,
                message_id,
                on: false,
            }));
        }
        if let Some((jid, name, message_id, ts)) = open {
            return Some(app.open_at(jid, name, message_id, ts));
        }
        return Some(Outcome::None);
    }

    // Settings: escape closes it, the arrows choose a rule and enter changes it.
    // Only a writable card answers enter, so a read-only one cannot pretend.
    if app.settings.is_some() {
        let mut set: Option<(&'static str, &'static str)> = None;
        let mut close = false;
        if let Some(card) = &mut app.settings {
            match code {
                KeyCode::Esc | KeyCode::Char('p') => close = true,
                KeyCode::Up => card.up(),
                KeyCode::Down => card.down(),
                KeyCode::Enter => set = card.next_value(),
                _ => {}
            }
        }
        if close {
            app.settings = None;
        }
        // n takes the name into the box: the name is a setting the account
        // holds, like the about text, and the box is where words are typed.
        if matches!(code, KeyCode::Char('n'))
            && let Some(card) = &app.settings
            && let Some(profile) = &card.profile
        {
            let name = profile.push_name.clone();
            app.settings = None;
            app.save_draft();
            app.composer = name;
            app.caret_to_end();
            app.name_edit = true;
            app.focus = Focus::Composer;
            app.status = String::from("name · enter saves · esc leaves it");
            return Some(Outcome::None);
        }
        // a takes the about text into the box: it is the one part of the
        // profile a linked device can change, and the box is where words are
        // typed in this client.
        if matches!(code, KeyCode::Char('a'))
            && let Some(card) = &app.settings
            && let Some(profile) = &card.profile
        {
            let about = profile.about.clone();
            app.settings = None;
            // What was being typed belongs to its chat, not to this.
            app.save_draft();
            app.composer = about;
            app.caret_to_end();
            app.about_edit = true;
            app.focus = Focus::Composer;
            app.status = String::from("about · enter saves · esc leaves it");
            return Some(Outcome::None);
        }
        if let Some((field, value)) = set {
            app.status = String::from(crate::app::CHANGING_PRIVACY_LINE);
            // The answer to the change carries every rule the account returned,
            // so the card ends up drawing what is true whether the change was
            // taken or refused - a row that kept a refused value would be a
            // lie. Nothing is read again: a second read is only a chance for the
            // two answers to disagree, and it lands last, so a read that says
            // the account cannot write would put a read-only card over a change
            // that had just been made.
            return Some(Outcome::Send(Command::PrivacySet {
                field: field.to_string(),
                value: value.to_string(),
            }));
        }
        return Some(Outcome::None);
    }

    // Diagnostics is mostly read-only: escape or d closes it, and x asks before
    // it deletes the files this device downloaded.
    if app.diagnostics.is_some() {
        match code {
            KeyCode::Esc | KeyCode::Char('d') => app.diagnostics = None,
            KeyCode::Char('x') => {
                app.open_overlay(crate::overlay::Overlay::confirm_clear_cache());
            }
            _ => {}
        }
        return Some(Outcome::None);
    }

    // The poll picker owns the keyboard while it is up. Space picks an answer,
    // and enter sends what is picked; nothing picked is a vote taken back.
    if let Some(picker) = &mut app.poll {
        let mut send = false;
        let mut close = false;
        match code {
            KeyCode::Esc => close = true,
            KeyCode::Up => picker.prev(),
            KeyCode::Down => picker.next(),
            KeyCode::Char(' ') => {
                if !picker.toggle() {
                    app.status = format!(
                    "this poll takes {}",
                    crate::ui::counted(picker.max as usize, "answer", "answers")
                );
                }
            }
            KeyCode::Char(c) if ('1'..='9').contains(&c) => {
                let index = (c as usize) - ('1' as usize);
                if index < picker.options.len() {
                    picker.selected = index;
                    picker.toggle();
                }
            }
            KeyCode::Enter => send = true,
            _ => {}
        }
        let message_id = picker.message_id.clone();
        let options = picker.chosen();
        if send || close {
            app.poll = None;
        }
        if send {
            return match app.open.as_ref().map(|open| open.jid.clone()) {
                Some(chat_jid) => {
                    app.status = if options.is_empty() {
                        String::from("taking the vote back…")
                    } else {
                        String::from("voting…")
                    };
                    Some(Outcome::Send(Command::PollVote {
                        chat_jid,
                        message_id,
                        options,
                    }))
                }
                None => {
                    app.status = String::from("open a chat first");
                    Some(Outcome::None)
                }
            };
        }
        return Some(Outcome::None);
    }

    // The disappearing chooser owns the keyboard while it is up. It is one
    // answer about one chat, and nothing else.
    if let Some(picker) = &mut app.disappearing {
        let mut choose = false;
        let mut close = false;
        match code {
            KeyCode::Esc => close = true,
            KeyCode::Up => picker.prev(),
            KeyCode::Down => picker.next(),
            // A chat's timer is part of the account, so the answer is asked
            // about once before it goes: the cursor opens on "off" for a chat
            // this device was not told about, and one press must not turn a
            // chat's disappearing messages off by accident.
            KeyCode::Enter => {
                if picker.asking {
                    choose = true;
                } else {
                    picker.asking = true;
                }
            }
            _ => {}
        }
        let chat_jid = picker.chat_jid.clone();
        let chat_name = picker.chat_name.clone();
        let (word, secs) = picker.chosen();
        if choose || close {
            app.disappearing = None;
        }
        if choose {
            // The timer is part of the account, so the line says it is being set
            // until the account answers. Saying it was set here would be
            // claiming a change that had only been asked for.
            app.status = format!("{chat_name}: setting disappearing messages to {word}\u{2026}");
            app.pending_timer = Some((chat_jid.clone(), chat_name, word.to_string()));
            return Some(Outcome::Send(Command::Disappearing { chat_jid, secs }));
        }
        return Some(Outcome::None);
    }

    // The reaction picker owns the keyboard while it is up. It is one emoji on
    // the message it was opened on, and nothing else.
    if let Some(picker) = &mut app.react {
        let mut pick: Option<String> = None;
        let mut close = false;
        match code {
            KeyCode::Esc => close = true,
            KeyCode::Left | KeyCode::Up => picker.prev(),
            KeyCode::Right | KeyCode::Down => picker.next(),
            KeyCode::Enter => pick = Some(picker.chosen().to_string()),
            KeyCode::Char(c) if ('1'..='6').contains(&c) => {
                picker.selected = (c as usize) - ('1' as usize);
                pick = Some(picker.chosen().to_string());
            }
            _ => {}
        }
        let message_id = picker.message_id.clone();
        let removes = picker.chosen_removes();
        if pick.is_some() || close {
            app.react = None;
        }
        if let Some(emoji) = pick {
            return match app.open.as_ref().map(|open| open.jid.clone()) {
                Some(chat_jid) if removes => {
                    app.status = String::from("taking the reaction off…");
                    Some(Outcome::Send(Command::Unreact {
                        chat_jid,
                        message_id,
                    }))
                }
                Some(chat_jid) => {
                    app.status = format!("reacting {emoji}…");
                    Some(Outcome::Send(Command::React {
                        chat_jid,
                        message_id,
                        emoji,
                    }))
                }
                None => {
                    app.status = String::from("open a chat first");
                    Some(Outcome::None)
                }
            };
        }
        return Some(Outcome::None);
    }

    // The message-actions menu owns the keyboard while it is up. Every action is
    // about the message it was opened on, so the menu carries the id and the
    // actions look nothing up themselves.
    if let Some(menu) = &mut app.actions {
        let mut chosen: Option<crate::actions::Action> = None;
        let mut close = false;
        match code {
            KeyCode::Esc => close = true,
            KeyCode::Up => menu.up(),
            KeyCode::Down => menu.down(),
            KeyCode::Enter => {
                let action = menu.chosen();
                if action.asks_first() && !menu.confirm {
                    menu.confirm = true;
                } else {
                    chosen = Some(action);
                    close = true;
                }
            }
            KeyCode::Char(c) => match crate::actions::Action::from_key(c) {
                Some(action) if action.asks_first() && !menu.confirm => menu.confirm = true,
                other => chosen = other,
            },
            _ => {}
        }
        let message_id = menu.message_id.clone();
        let preview = menu.preview.clone();
        if chosen.is_some() || close {
            app.actions = None;
        }
        // A message the bridge confirmed without an id is still a message that
        // went out, so it stays on screen. Nothing that has to name it on the
        // wire can work, though, and pressing the key anyway says so instead of
        // sending a request with an empty id that could never land.
        if let Some(action) = chosen
            && action.needs_id()
            && message_id.trim().is_empty()
        {
            app.status =
                String::from("this message went out with no id, so it cannot be named to WhatsApp");
            return Some(Outcome::None);
        }
        return match chosen {
            Some(crate::actions::Action::Retry) => Some(app.retry_failed(&message_id)),
            Some(crate::actions::Action::Reply) => {
                // The same thing R does: the box takes the focus, because the
                // next thing to type is the answer.
                app.reply_to = Some(message_id);
                app.focus = Focus::Composer;
                app.status = String::from("replying · esc cancels");
                Some(Outcome::None)
            }
            Some(crate::actions::Action::Star) => Some(app.toggle_star()),
            Some(crate::actions::Action::Played) => Some(app.mark_played_cursor()),
            Some(crate::actions::Action::Forward) => {
                app.forward = Some(crate::forward::ForwardPicker::new(
                    app.chats.clone(),
                    message_id,
                    preview,
                ));
                Some(Outcome::None)
            }
            Some(crate::actions::Action::Copy) => match app.copied_text(&message_id) {
                Some(text) => {
                    // A note rather than the line: the line may be carrying a
                    // failure or a download the person still has to read, and a
                    // copy is not worth losing one of those. The note goes on its
                    // own after four seconds.
                    let count = text.chars().count();
                    app.toast(&format!("copied {count} characters"));
                    Some(Outcome::Copy(text))
                }
                // A photo has no text, but the file it was saved as has a path,
                // and that path is what a person can paste somewhere else.
                None => match app.copied_path(&message_id) {
                    Some(path) => {
                        app.toast("copied the file's path");
                        Some(Outcome::Copy(path))
                    }
                    None => {
                        app.status = String::from("that message has nothing to copy");
                        Some(Outcome::None)
                    }
                },
            },
            Some(crate::actions::Action::Info) => {
                // The same thing ctrl-i does: the card asks and shows what comes
                // back.
                match app.open.as_ref().map(|open| open.jid.clone()) {
                    Some(chat_jid) => {
                        app.info = Some(crate::info::InfoCard::loading(
                    String::from("c@s.whatsapp.net"),
                    message_id.clone(),
                ));
                        Some(Outcome::Send(Command::MessageInfo {
                            chat_jid,
                            message_id,
                        }))
                    }
                    None => {
                        app.status = String::from("open a chat first");
                        Some(Outcome::None)
                    }
                }
            }
            Some(crate::actions::Action::Download) => Some(app.fetch_media_cursor()),
            Some(crate::actions::Action::Vote) => {
                // A poll is a list of answers, so the menu hands over to the
                // picker with the poll it was opened on.
                let poll = app
                    .open
                    .as_ref()
                    .and_then(|open| open.messages.iter().find(|m| m.id == message_id))
                    .and_then(|m| m.poll.clone());
                match poll {
                    Some(poll) => {
                        app.poll = Some(crate::poll::PollPicker::new(message_id, &poll));
                        app.status = String::from("space picks · enter votes · esc cancels");
                        Some(Outcome::None)
                    }
                    None => {
                        app.status = String::from("that message is not a poll");
                        Some(Outcome::None)
                    }
                }
            }
            Some(crate::actions::Action::Jump) => Some(app.jump_to_quote()),
            Some(crate::actions::Action::React) => {
                // One emoji out of a small set, so the menu hands over to the
                // picker rather than sending anything itself.
                app.react = Some(crate::react::ReactPicker::new(message_id));
                app.status = String::from("pick a reaction · esc cancels");
                Some(Outcome::None)
            }
            Some(crate::actions::Action::Edit) => {
                // The box takes the text that is there, so a small correction is
                // a small edit, and Enter sends the new text to the same message.
                let original = app
                    .open
                    .as_ref()
                    .and_then(|open| open.messages.iter().find(|m| m.id == message_id))
                    .and_then(|message| message.text.clone())
                    .unwrap_or_default();
                // The box is about to hold the message, not the draft: the
                // draft is saved with its chat first, and comes back after.
                app.save_draft();
                app.composer = original;
                app.editing = app
                    .open
                    .as_ref()
                    .map(|open| (open.jid.clone(), message_id.clone()));
                app.focus = Focus::Composer;
                app.status = String::from("editing · enter saves · esc cancels");
                Some(Outcome::None)
            }
            Some(crate::actions::Action::Delete) => {
                // Deleting here deletes on this device: WhatsApp's own copy
                // stays, and the daemon keeps the row with a tombstone so a
                // later sync does not bring it back into view.
                match app.open.as_ref().map(|open| open.jid.clone()) {
                    Some(chat_jid) => {
                        app.status = String::from("deleting from this device…");
                        Some(Outcome::Send(Command::DeleteLocal {
                            chat_jid,
                            message_id,
                        }))
                    }
                    None => {
                        app.status = String::from("open a chat first");
                        Some(Outcome::None)
                    }
                }
            }
            Some(crate::actions::Action::Revoke) => {
                // Taking it back from everyone is the one that cannot be
                // undone, and the menu has already asked once.
                match app.open.as_ref().map(|open| open.jid.clone()) {
                    Some(chat_jid) => {
                        app.status = String::from("taking it back for everyone…");
                        Some(Outcome::Send(Command::Revoke {
                            chat_jid,
                            message_id,
                        }))
                    }
                    None => {
                        app.status = String::from("open a chat first");
                        Some(Outcome::None)
                    }
                }
            }
            None => Some(Outcome::None),
        };
    }

    // The forward chooser owns the keyboard while it is up: it walks the chat
    // list and Enter sends the message on.
    if let Some(picker) = &mut app.forward {
        let mut chosen: Option<String> = None;
        let mut close = false;
        match code {
            KeyCode::Esc => close = true,
            KeyCode::Up => picker.up(),
            KeyCode::Down => picker.down(),
            KeyCode::Enter => {
                chosen = picker.chosen().map(|chat| chat.jid.clone());
                close = true;
            }
            _ => {}
        }
        let message_id = picker.message_id.clone();
        let from = app.open.as_ref().map(|open| open.jid.clone());
        if close {
            app.forward = None;
        }
        if let (Some(to), Some(from)) = (chosen, from) {
            app.status = String::from("forwarding…");
            return Some(Outcome::Send(Command::Forward {
                chat_jid: from,
                message_id,
                to_jid: vec![to],
            }));
        }
        return Some(Outcome::None);
    }

    // The label chooser owns the keyboard while it is up.
    if let Some(picker) = &mut app.label_picker {
        let mut chosen: Option<Option<String>> = None;
        let mut close = false;
        let mut start: Option<crate::app::LabelName> = None;
        let mut rename: Option<(String, String)> = None;
        let mut delete: Option<String> = None;
        let mut notice: Option<&'static str> = None;
        match code {
            KeyCode::Esc => close = true,
            KeyCode::Up => picker.up(),
            KeyCode::Down => picker.down(),
            KeyCode::Enter => {
                chosen = Some(picker.chosen());
                close = true;
            }
            KeyCode::Char('n') => {
                start = Some(crate::app::LabelName::New);
                close = true;
            }
            KeyCode::Char('r') => {
                match picker.current() {
                    Some(label) => {
                        rename = Some((label.id.clone(), label.name.clone()));
                        // The box takes over from here, so the chooser gets out
                        // of the way of the keys that are about to be typed.
                        close = true;
                    }
                    // "all chats" is a row, not a label: saying which row this
                    // needs is better than a key that does nothing.
                    None => notice = Some("move down to a label to rename it"),
                }
            }
            KeyCode::Char('d') => {
                match picker.current() {
                    Some(label) => delete = Some(label.id.clone()),
                    None => notice = Some("move down to a label to delete it"),
                }
            }
            _ => {}
        }
        if close {
            app.label_picker = None;
        }
        if let Some(filter) = chosen {
            app.set_label_filter(filter);
        }
        if let Some(kind) = start {
            app.begin_label_name(kind);
            return Some(Outcome::None);
        }
        if let Some((id, name)) = rename {
            app.begin_label_name(crate::app::LabelName::Rename(id));
            app.composer = name;
            app.caret_to_end();
            return Some(Outcome::None);
        }
        if let Some(id) = delete {
            return Some(app.ask_label_delete(id));
        }
        if let Some(text) = notice {
            app.status = String::from(text);
        }
        return Some(Outcome::None);
    }

    // The info card is read-only: escape or i closes it.
    if app.info.is_some() {
        if matches!(code, KeyCode::Esc | KeyCode::Char('i')) {
            app.info = None;
        }
        return Some(Outcome::None);
    }

    // The blocklist owns the keyboard: walk it, u to unblock.
    if app.blocked.is_some() {
        let mut unblock: Option<String> = None;
        let mut close = false;
        if let Some(card) = &mut app.blocked {
            match code {
                KeyCode::Esc | KeyCode::Char('x') if ctrl => close = true,
                KeyCode::Esc => close = true,
                KeyCode::Up => card.up(),
                KeyCode::Down => card.down(),
                KeyCode::Char('u') => unblock = card.ask_unblock(),
                _ => {}
            }
        }
        if close {
            app.blocked = None;
        }
        return Some(match unblock {
            Some(jid) => {
                app.status = String::from("unblocking…");
                Outcome::Send(Command::Block { jid, on: false })
            }
            None => Outcome::None,
        });
    }

    // The new-group card owns the keyboard: two fields, tab between them.
    if app.group_create.is_some() {
        let mut create: Option<(String, Vec<String>)> = None;
        let mut close = false;
        if let Some(card) = &mut app.group_create {
            match code {
                KeyCode::Esc => close = true,
                KeyCode::Tab | KeyCode::BackTab => card.tab(),
                KeyCode::Backspace => card.backspace(),
                KeyCode::Enter => {
                    if card.can_create() {
                        create = Some((card.name.trim().to_string(), card.participants()));
                    } else {
                        card.set_error(String::from(
                            "a group needs a name and at least one person",
                        ));
                    }
                }
                KeyCode::Char(c) => card.type_char(c),
                _ => {}
            }
        }
        if let Some((name, participants)) = create {
            app.group_create = None;
            app.pending_group_create = true;
            app.status = String::from("creating the group…");
            return Some(Outcome::Send(Command::GroupCreate { name, participants }));
        }
        if close {
            app.group_create = None;
        }
        return Some(Outcome::None);
    }

    // The poll composer owns the keyboard while it is up: the question, then the
    // answers one at a time, then how many may be picked, then the poll itself
    // for a last look before it goes.
    if app.poll_compose.is_some() {
        let mut send = None;
        let mut close = false;
        if let Some(compose) = app.poll_compose.as_mut() {
            match code {
                KeyCode::Esc => close = compose.back(),
                KeyCode::Backspace => compose.backspace(),
                KeyCode::Enter => {
                    if let Some(command) = compose.enter() {
                        send = Some(command);
                        close = true;
                    }
                }
                KeyCode::Char(c) if !ctrl => compose.type_char(c),
                _ => {}
            }
        }
        let line = app.poll_compose.as_ref().map(|compose| compose.line());
        if close {
            app.poll_compose = None;
            app.status.clear();
        } else if let Some(line) = line {
            app.status = line;
        }
        if let Some(command) = send {
            return Some(Outcome::Send(command));
        }
        return Some(Outcome::None);
    }

    // The new-chat box owns the keyboard while it is up: a number, enter opens
    // the chat, escape leaves without one.
    if app.new_chat.is_some() {
        match code {
            KeyCode::Esc => {
                app.new_chat = None;
                app.status.clear();
            }
            KeyCode::Enter => return Some(app.open_new_chat()),
            KeyCode::Backspace => app.new_chat_backspace(),
            KeyCode::Char(c) if !ctrl => app.new_chat_char(c),
            _ => {}
        }
        return Some(Outcome::None);
    }

    // The date box owns the keyboard while it is up: type a day, enter jumps.
    if app.jump.is_some() {
        let mut jump: Option<(i64, String)> = None;
        let mut close = false;
        if let Some(box_) = &mut app.jump {
            match code {
                KeyCode::Esc => close = true,
                KeyCode::Backspace => box_.backspace(),
                KeyCode::Enter => match box_.day_end_ms() {
                    Ok(ts) => jump = Some((ts, box_.input.trim().to_string())),
                    Err(why) => box_.set_error(why),
                },
                KeyCode::Char(c) => box_.type_char(c),
                _ => {}
            }
        }
        if let Some((ts, day)) = jump {
            let chat = app.open.as_ref().map(|open| open.jid.clone());
            app.jump = None;
            return Some(match chat {
                Some(chat_jid) => {
                    app.status = String::from("jumping…");
                    // The page that comes back says whether it holds anything
                    // from that day. Remembering which day was asked for is what
                    // lets the screen say so instead of leaving a silent jump.
                    app.pending_jump_day = Some(day);
                    Outcome::Send(Command::LoadAround {
                        chat_jid,
                        ts,
                        limit: 50,
                    })
                }
                None => {
                    app.status = String::from("open a chat first");
                    Outcome::None
                }
            });
        }
        if close {
            app.jump = None;
        }
        return Some(Outcome::None);
    }

    // The find line under a thread's header owns the keyboard while it is up:
    // typing goes into it, enter moves to the next match, esc puts it away.
    if app.thread_find.is_some() && app.focus != Focus::Composer && !app.overlay_up() {
        match code {
            KeyCode::Esc => app.close_thread_find(),
            KeyCode::Enter => app.find_next(),
            KeyCode::Backspace => app.find_backspace(),
            KeyCode::Char('N') if !ctrl => app.find_prev(),
            KeyCode::Char(c) if !ctrl => app.find_type(c),
            _ => {}
        }
        return Some(Outcome::None);
    }

    // The status composer owns the keyboard: typing goes into it, enter posts.
    // The picker is modal over the composer: while it is up its keys are its own.
    if app.status_composer.is_some() && app.picker.is_none() {
        let mut post = false;
        let mut close = false;
        let mut attach = false;
        if let Some(composer) = &mut app.status_composer {
            match code {
                KeyCode::Esc => close = true,
                KeyCode::Enter => {
                    if composer.too_long() {
                        composer.set_error(format!(
                            "that is {} characters, and a status takes at most {}",
                            composer.text.trim().chars().count(),
                            composer.limit()
                        ));
                    } else if composer.can_post() {
                        post = true;
                    } else {
                        composer.set_error(String::from("a status needs some text"));
                    }
                }
                KeyCode::Backspace => composer.backspace(),
                // ctrl-a, not a: the letter has to be typeable in a status,
                // and "a" is the first letter of most sentences.
                KeyCode::Char('a') if ctrl => {
                    attach = true;
                }
                KeyCode::Char(c) => composer.type_char(c),
                _ => {}
            }
        }
        if attach {
            // The composer stays where it is: the picker draws over it and hands
            // the file back to the same draft.
            app.picker_for = crate::app::PickerFor::Status;
            app.picker = Some(crate::picker::Picker::open(crate::picker::Picker::starting_dir()));
            return Some(Outcome::None);
        }
        if post {
            let (text, attached) = app
                .status_composer
                .as_ref()
                .map(|composer| (composer.text.trim().to_string(), composer.path.clone()))
                .unwrap_or_default();
            // What is being posted decides the kind. A file that is neither a
            // photo nor a video is refused here, before it reaches the daemon.
            let (kind, path) = match &attached {
                None => (joney_protocol::StatusKind::Text, None),
                Some(path) => match App::media_kind(std::path::Path::new(path)) {
                    joney_protocol::MediaKind::Image => {
                        (joney_protocol::StatusKind::Image, Some(path.clone()))
                    }
                    joney_protocol::MediaKind::Video => {
                        (joney_protocol::StatusKind::Video, Some(path.clone()))
                    }
                    _ => {
                        if let Some(composer) = &mut app.status_composer {
                            composer.set_error(String::from(
                                "a status is a photo, a video, or text: that file is none of them",
                            ));
                        }
                        return Some(Outcome::None);
                    }
                },
            };
            // The daemon keys the post by this id, so two in one second are two
            // posts rather than one overwriting the other.
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|since| since.as_millis())
                .unwrap_or(0);
            let client_id = format!("status-{stamp}");
            app.status_composer = None;
            app.pending_status = Some(client_id.clone());
            app.status = String::from("posting your status…");
            return Some(Outcome::Send(Command::SendStatus {
                kind,
                text: Some(text),
                path,
                background: None,
                font: None,
                client_id,
            }));
        }
        if close {
            app.status_composer = None;
        }
        return Some(Outcome::None);
    }

    // The channel list owns the keyboard while it is up: the cursor picks one,
    // enter opens it, escape closes.
    if app.channels.is_some() {
        let mut open: Option<String> = None;
        let mut close = false;
        let mut create: Option<String> = None;
        if let Some(list) = &mut app.channels {
            // While a name is being typed, the keys belong to it.
            if list.creating.is_some() {
                match code {
                    KeyCode::Esc => list.creating = None,
                    KeyCode::Enter => create = list.name_to_create(),
                    KeyCode::Backspace => list.backspace_name(),
                    KeyCode::Char(c) => list.type_name(c),
                    _ => {}
                }
            } else {
                match code {
                    KeyCode::Esc | KeyCode::Char('k') => close = true,
                    KeyCode::Up => list.up(),
                    KeyCode::Down => list.down(),
                    KeyCode::Char('n') => list.start_creating(),
                    KeyCode::Enter => open = list.chosen().map(|channel| channel.id.clone()),
                    _ => {}
                }
            }
        }
        if let Some(name) = create {
            if let Some(list) = &mut app.channels {
                list.creating = None;
            }
            app.status = String::from("creating the channel…");
            return Some(Outcome::Send(Command::ChannelCreate {
                name,
                description: None,
            }));
        }
        if close {
            app.channels = None;
        }
        if let Some(id) = open {
            app.channels = None;
            app.channel = Some(crate::channel::ChannelCard::loading(id.clone()));
            return Some(Outcome::Send(Command::ChannelInfo { id }));
        }
        return Some(Outcome::None);
    }

    // The channel card owns the keyboard. Enter asks for the last posts; follow,
    // unfollow and mute ask first and act on the second press, because they
    // change the account.
    if app.channel.is_some() {
        let mut send: Option<Command> = None;
        let mut close = false;
        let mut status: Option<String> = None;
        if let Some(card) = &mut app.channel {
            let id = card.id.clone();
            match code {
                KeyCode::Esc | KeyCode::Char('k') => close = true,
                KeyCode::Enter => {
                    close = true;
                    status = Some(String::from("loading the last posts…"));
                    send = Some(Command::ChannelMessages {
                        id,
                        before: None,
                        count: Some(30),
                    });
                }
                KeyCode::Char('f') => match card.ask(crate::channel::Pending::Follow) {
                    Some(_) => {
                        status = Some(String::from("following…"));
                        send = Some(Command::ChannelFollow { id, on: true });
                    }
                    None => status = Some(String::from("press f again to follow")),
                },
                KeyCode::Char('u') => match card.ask(crate::channel::Pending::Unfollow) {
                    Some(_) => {
                        status = Some(String::from("unfollowing…"));
                        send = Some(Command::ChannelFollow { id, on: false });
                    }
                    None => status = Some(String::from("press u again to unfollow")),
                },
                KeyCode::Char('m') => {
                    // The server's own mute state decides which way the key
                    // goes; when it is unknown, the safe half is muting.
                    let muted = card
                        .info
                        .as_ref()
                        .and_then(|info| info.muted)
                        .unwrap_or(false);
                    let (pending, on, asking, doing) = if muted {
                        (
                            crate::channel::Pending::Unmute,
                            false,
                            "press m again to unmute",
                            "unmuting…",
                        )
                    } else {
                        (
                            crate::channel::Pending::Mute,
                            true,
                            "press m again to mute",
                            "muting…",
                        )
                    };
                    match card.ask(pending) {
                        Some(_) => {
                            status = Some(String::from(doing));
                            send = Some(Command::ChannelMute { id, on });
                        }
                        None => status = Some(String::from(asking)),
                    }
                }
                _ => {}
            }
        }
        if close {
            app.channel = None;
        }
        if let Some(text) = status {
            app.status = text;
        }
        return Some(match send {
            Some(command) => Outcome::Send(command),
            None => Outcome::None,
        });
    }

    // The group card owns the keyboard while it is up. It scrolls the members,
    // and every change to the group asks for a second press first. A picker over
    // it is the top of the stack: a card that took the picker's keys would leave
    // a file chosen by a keypress the picker never saw.
    if app.picker.is_none()
        && let Some(card) = &mut app.group
    {
        let mut leave: Option<String> = None;
        let mut change: Option<Command> = None;
        let mut status: Option<String> = None;
        if card.topic_edit.is_some() {
            // While a topic is being typed, the keys belong to it.
            match code {
                KeyCode::Esc => card.topic_edit = None,
                KeyCode::Enter => {
                    if let Some(topic) = card.topic_to_set() {
                        let length = topic.chars().count();
                        if length > crate::group::MAX_GROUP_TOPIC_CHARS {
                            status = Some(format!(
                                "that topic is {length} characters, and a group's description takes at most {}",
                                crate::group::MAX_GROUP_TOPIC_CHARS
                            ));
                        } else {
                            let jid = card.jid.clone();
                            card.topic_edit = None;
                            status = Some(String::from("changing the group's topic…"));
                            change = Some(Command::GroupSet {
                                jid,
                                field: joney_protocol::GroupField::Topic,
                                value: topic,
                            });
                        }
                    }
                }
                KeyCode::Backspace => card.backspace_topic(),
                KeyCode::Char(c) => card.type_topic_char(c),
                _ => {}
            }
        } else if card.naming.is_some() {
            // While a name is being typed, the keys belong to it.
            match code {
                KeyCode::Esc => card.naming = None,
                KeyCode::Enter => {
                    if let Some(name) = card.name_to_set() {
                        let length = name.chars().count();
                        if length > crate::group::MAX_GROUP_NAME_CHARS {
                            status = Some(format!(
                                "that name is {length} characters, and a group's name takes at most {}",
                                crate::group::MAX_GROUP_NAME_CHARS
                            ));
                        } else {
                            let jid = card.jid.clone();
                            card.naming = None;
                            status = Some(String::from("renaming the group…"));
                            change = Some(Command::GroupSet {
                                jid,
                                field: joney_protocol::GroupField::Name,
                                value: name,
                            });
                        }
                    }
                }
                KeyCode::Backspace => card.backspace_name(),
                KeyCode::Char(c) => card.type_name_char(c),
                _ => {}
            }
        } else if card.adding.is_some() {
            // While numbers are being typed, the keys belong to the prompt.
            match code {
                KeyCode::Esc => card.adding = None,
                KeyCode::Enter => {
                    if let Some(people) = card.numbers_to_add() {
                        let jid = card.jid.clone();
                        card.adding = None;
                        // The add request has no invite option, so the invite is
                        // the group's link sent to them: a different command,
                        // because it is a different thing happening.
                        if card.add_with_invite {
                            status = Some(String::from("sending the invite link…"));
                            change = Some(Command::GroupInvitePeople {
                                jid,
                                participants: people,
                            });
                        } else {
                            status = Some(String::from("adding…"));
                            change = Some(Command::GroupAdd {
                                jid,
                                participants: people,
                                send_invite: false,
                            });
                        }
                    }
                }
                KeyCode::Backspace => card.backspace_digit(),
                // Before the digit arm: the numbers box takes any character, so
                // v would be typed into it rather than choosing the invite.
                KeyCode::Char('v') => card.toggle_invite(),
                KeyCode::Char(c) => card.type_digit(c),
                _ => {}
            }
        } else {
            match code {
                KeyCode::Esc => {
                    // Escape closes the waiting list first, then the card: the
                    // list is a reading of the group, not a screen of its own.
                    if card.requests.is_some() {
                        card.close_requests();
                    } else {
                        app.group = None;
                    }
                }
                KeyCode::Char('g') => app.group = None,
                KeyCode::Up => {
                    if card.requests.is_some() {
                        card.request_up();
                    } else {
                        card.up();
                    }
                }
                KeyCode::Down => {
                    if card.requests.is_some() {
                        card.request_down();
                    } else {
                        card.down();
                    }
                }
                KeyCode::Char('y') | KeyCode::Char('x') if card.requests.is_some() => {
                    // One key for each way, and the second press is the one that
                    // changes the account.
                    let approve = code == KeyCode::Char('y');
                    if let Some((approve, who)) = card.ask_request(approve) {
                        let jid = card.jid.clone();
                        status = Some(String::from(if approve {
                            "letting them in…"
                        } else {
                            "turning them away…"
                        }));
                        change = Some(Command::GroupRequest {
                            jid,
                            participant: who,
                            approve,
                        });
                    }
                }
                KeyCode::Char('a') => card.start_adding(),
                KeyCode::Char('n') => card.start_naming(),
                KeyCode::Char('t') => card.start_topic(),
                KeyCode::Char('P') => {
                    app.picker_for = crate::app::PickerFor::Photo;
                    app.picker = Some(crate::picker::Picker::open(
                        crate::picker::Picker::starting_dir(),
                    ));
                }
                KeyCode::Char('L') => {
                    if let Some(rule) = card.ask_rule(crate::group::Rule::Locked) {
                        status = Some(String::from("changing the group's rules…"));
                        change = Some(Command::GroupSet {
                            jid: card.jid.clone(),
                            field: rule.field(),
                            value: rule.value(!card.rule_is_on(rule)),
                        });
                    }
                }
                KeyCode::Char('J') => {
                    if let Some(rule) = card.ask_rule(crate::group::Rule::JoinApproval) {
                        status = Some(String::from("changing the group's rules…"));
                        change = Some(Command::GroupSet {
                            jid: card.jid.clone(),
                            field: rule.field(),
                            value: rule.value(!card.rule_is_on(rule)),
                        });
                    }
                }
                KeyCode::Char('M') => {
                    if let Some(rule) = card.ask_rule(crate::group::Rule::MemberAdd) {
                        status = Some(String::from("changing the group's rules…"));
                        change = Some(Command::GroupSet {
                            jid: card.jid.clone(),
                            field: rule.field(),
                            value: rule.value(!card.rule_is_on(rule)),
                        });
                    }
                }
                KeyCode::Char('A') => {
                    if let Some(rule) = card.ask_rule(crate::group::Rule::Announce) {
                        status = Some(String::from("changing the group's rules…"));
                        change = Some(Command::GroupSet {
                            jid: card.jid.clone(),
                            field: rule.field(),
                            value: rule.value(!card.rule_is_on(rule)),
                        });
                    }
                }
                KeyCode::Char('i') => {
                    status = Some(String::from("asking for the invite link…"));
                    change = Some(Command::GroupInvite { jid: card.jid.clone() });
                }
                KeyCode::Char('R') => {
                    // Reading the list changes nothing, so one press is enough.
                    app.pending_requests = true;
                    status = Some(String::from("asking who is waiting to join…"));
                    change = Some(Command::GroupRequests { jid: card.jid.clone() });
                }
                KeyCode::Char('e') => {
                    status = Some(String::from("writing the member list…"));
                    change = Some(Command::GroupExportParticipants { jid: card.jid.clone() });
                }
                KeyCode::Char('l') => {
                    if card.ask_leave() {
                        leave = Some(card.jid.clone());
                    }
                }
                KeyCode::Char('r') => {
                    if let Some((_, who)) = card.ask(crate::group::Change::Remove) {
                        status = Some(String::from("removing…"));
                        change = Some(Command::GroupRemove {
                            jid: card.jid.clone(),
                            participants: vec![who],
                        });
                    }
                }
                KeyCode::Char('p') => {
                    // The card knows whether this member is an admin, so one key
                    // goes both ways and the line above says which it will do.
                    let admin = card
                        .chosen()
                        .map(|p| p.is_admin || p.is_super_admin)
                        .unwrap_or(false);
                    let asked = if admin {
                        crate::group::Change::Demote
                    } else {
                        crate::group::Change::Promote
                    };
                    if let Some((_, who)) = card.ask(asked) {
                        let jid = card.jid.clone();
                        status = Some(String::from(if admin { "demoting…" } else { "promoting…" }));
                        change = Some(if admin {
                            Command::GroupDemote {
                                jid,
                                participants: vec![who],
                            }
                        } else {
                            Command::GroupPromote {
                                jid,
                                participants: vec![who],
                            }
                        });
                    }
                }
                _ => {}
            }
        }
        if let Some(text) = status {
            app.status = text;
        }
        if let Some(command) = change {
            return Some(Outcome::Send(command));
        }
        return Some(match leave {
            Some(jid) => {
                app.group = None;
                app.status = String::from("leaving the group…");
                Outcome::Send(Command::GroupLeave { jid })
            }
            None => Outcome::None,
        });
    }

    // The picker owns the keyboard while it is up.
    if let Some(picker) = &mut app.picker {
        let mut chosen: Option<std::path::PathBuf> = None;
        let mut close = false;
        match code {
            KeyCode::Esc => close = true,
            KeyCode::Up => picker.up(),
            KeyCode::Down => picker.down(),
            KeyCode::Backspace => {
                if picker.back() == crate::picker::Outcome::Closed {
                    close = true;
                }
            }
            KeyCode::Enter => match picker.enter() {
                crate::picker::Outcome::Chose(path) => {
                    chosen = Some(path);
                    close = true;
                }
                crate::picker::Outcome::Closed => close = true,
                crate::picker::Outcome::Stayed => {}
            },
            _ => {}
        }
        if close {
            app.picker = None;
        }
        if let Some(path) = chosen {
            if app.picker_for == crate::app::PickerFor::Photo {
                app.picker_for = crate::app::PickerFor::Send;
                if let Some(card) = &app.group {
                    app.pending_photo = true;
                    app.status = String::from("sending the group photo…");
                    return Some(Outcome::Send(Command::GroupSet {
                        jid: card.jid.clone(),
                        field: joney_protocol::GroupField::Photo,
                        value: path.to_string_lossy().into_owned(),
                    }));
                }
                app.status = String::from("no group is open to put a photo on");
                return Some(Outcome::None);
            }
            if app.picker_for == crate::app::PickerFor::Status {
                app.picker_for = crate::app::PickerFor::Send;
                if let Some(composer) = &mut app.status_composer {
                    composer.attach(path);
                }
                return Some(Outcome::None);
            }
            return Some(app.attach_file(path));
        }
        return Some(Outcome::None);
    }

    // A search owns the keyboard while it is up: every character is part of the
    // query, which is the opposite of the rest of the app.
    if let Some(search) = &mut app.search {
        let mut wanted: Option<Command> = None;
        let mut close = false;
        let mut open: Option<(String, String, String, joney_protocol::Timestamp)> = None;
        match code {
            KeyCode::Esc => close = true,
            KeyCode::Enter => {
                if let Some(hit) = search.selected_hit() {
                    open = Some((
                        hit.chat_jid.clone(),
                        hit.chat_name.clone(),
                        hit.message.id.clone(),
                        hit.message.ts,
                    ));
                    close = true;
                }
            }
            KeyCode::Up => search.up(),
            KeyCode::Down => search.down(),
            KeyCode::Backspace => {
                search.backspace();
                wanted = search.command();
            }
            KeyCode::Char(c) if !ctrl => {
                search.push(c);
                wanted = search.command();
            }
            _ => {}
        }
        if close {
            app.search = None;
        }
        if let Some((jid, name, message_id, ts)) = open {
            return Some(app.open_at(jid, name, message_id, ts));
        }
        return Some(match wanted {
            Some(command) => Outcome::Send(command),
            None => Outcome::None,
        });
    }

    // An overlay owns the keyboard while it is up: nothing behind it is usable
    // until it closes, which is the point of asking.
    if app.overlay.is_some() {
        let outcome = match code {
            KeyCode::Esc => app.close_overlay(),
            KeyCode::Char('n') | KeyCode::Char('N') => app.overlay_choose(false),
            KeyCode::Char('y') | KeyCode::Char('Y') => app.overlay_choose(true),
            KeyCode::Left => app.overlay_choose(false),
            KeyCode::Right => app.overlay_choose(true),
            KeyCode::Enter => app.accept_overlay(),
            KeyCode::Char('?') => app.close_overlay(),
            // The key list is a reference and longer than one box: these turn
            // its pages. On a confirm they do nothing.
            KeyCode::PageDown | KeyCode::Char(' ') => {
                if let Some(overlay) = &mut app.overlay {
                    overlay.turn_page(true);
                }
                Outcome::None
            }
            KeyCode::PageUp => {
                if let Some(overlay) = &mut app.overlay {
                    overlay.turn_page(false);
                }
                Outcome::None
            }
            _ => Outcome::None,
        };
        return Some(outcome);
    }

    // Ctrl-N is how a device gets paired: there is no other way into 10.2 yet.
    if ctrl && code == KeyCode::Char('n') {
        app.status = String::from("getting a code…");
        return Some(Outcome::Send(Command::AccountLoginQr {
            device_id: String::new(),
        }));
    }

    let outcome = match code {
        KeyCode::Char('q') if ctrl => Outcome::Quit,
        KeyCode::Char('c') if ctrl && app.focus != Focus::Composer => Outcome::Quit,
        KeyCode::Char('j') if ctrl && app.focus == Focus::Composer => app.on_newline(),
        // In the box the arrow keys move the caret rather than the focus: a typo
        // in the middle of a sentence is fixed where it is, not by deleting the
        // rest of the sentence first.
        KeyCode::Left if app.focus == Focus::Composer => app.move_caret(-1),
        KeyCode::Right if app.focus == Focus::Composer => app.move_caret(1),
        KeyCode::Home if app.focus == Focus::Composer => app.caret_to(false),
        KeyCode::End if app.focus == Focus::Composer => app.caret_to(true),
        // The key list and the unlink question. Neither is available while the
        // composer has the keys, where every character is text.
        KeyCode::Char('?') if !ctrl && app.focus != Focus::Composer => {
            app.open_overlay(crate::overlay::Overlay::help());
            Outcome::None
        }
        KeyCode::Char('f') if ctrl => {
            // In a thread, find it in the conversation being read: a line under
            // the header that jumps to each match. Anywhere else, the card, which
            // searches every chat.
            if app.focus == Focus::Thread && app.open.is_some() {
                app.open_thread_find()
            } else {
                let in_chat = app.open.as_ref().map(|open| open.jid.clone());
                app.search = Some(crate::search::Search::new(in_chat));
                Outcome::None
            }
        }
        KeyCode::Char('s') if ctrl => {
            app.starred = Some(crate::starred::Starred::loading());
            Outcome::Send(Command::StarredList {
                limit: crate::starred::LIMIT,
            })
        }
        KeyCode::Char('p') if ctrl => {
            app.settings = Some(crate::settings::Settings::loading());
            // Two answers: what this account says about itself, and its privacy
            // rules. The card draws each as it arrives.
            app.outbox.push(Command::ProfileGet);
            Outcome::Send(Command::PrivacyGet)
        }
        KeyCode::Char('d') if ctrl => {
            app.diagnostics = Some(crate::diagnostics::Diagnostics::loading());
            // Two commands, because they are two answers: the status is the
            // daemon's own view, the storage is what the files cost.
            app.outbox.push(Command::StorageInfo);
            Outcome::Send(Command::DaemonStatus)
        }
        KeyCode::Char('b') if ctrl => {
            let mut picker = crate::labels::LabelPicker::new(app.labels.clone());
            picker.select_filter(app.label_filter.as_deref());
            app.label_picker = Some(picker);
            app.status = String::from("labels · enter filters · n new · r rename · d delete");
            Outcome::None
        }
        KeyCode::Char('i') if ctrl && app.focus == Focus::List => {
            // Info is about one message, and the message it would be about is
            // the one under the thread's cursor, which is not on screen here.
            // Saying so is better than opening a card about something unseen.
            app.status = String::from("open the chat to see a message's info");
            Outcome::None
        }
        KeyCode::Char('i') if ctrl => {
            // Info is about one message, so it needs the thread's cursor.
            match (app.open.as_ref().map(|open| open.jid.clone()), app.cursor.clone()) {
                (Some(chat_jid), Some(message_id)) => {
                    app.info = Some(crate::info::InfoCard::loading(
                        chat_jid.clone(),
                        message_id.clone(),
                    ));
                    Outcome::Send(Command::MessageInfo {
                        chat_jid,
                        message_id,
                    })
                }
                _ => {
                    app.status = String::from("open a chat first");
                    Outcome::None
                }
            }
        }
        KeyCode::Char('x') if ctrl => {
            app.blocked = Some(crate::blocked::Blocked::loading());
            Outcome::Send(Command::BlocklistList)
        }
        KeyCode::Char('j') if ctrl && app.focus == Focus::List => {
            // The jump lands in a thread, and from the list the thread that
            // would move is the last one opened rather than the row under the
            // cursor: the day box would move something off screen.
            app.status = String::from("open the chat to jump to a day");
            Outcome::None
        }
        KeyCode::Char('j') if ctrl && app.focus != Focus::Composer => {
            app.jump = Some(crate::jump::JumpToDate::new());
            Outcome::None
        }
        KeyCode::Char('t') if ctrl => {
            app.status_composer = Some(crate::status::StatusComposer::new());
            Outcome::None
        }
        KeyCode::Char('k') if ctrl => {
            // A channel card is about the channel that is open, and a channel is
            // the only thing it can describe: a person's jid has no name or
            // follower count to ask for, and asking would be a made-up answer.
            // The channel the person is looking at: the row under the cursor in
            // the list, the open chat in the thread.
            let looked_at = match app.focus {
                Focus::List => app.selected_chat().map(|chat| chat.jid.clone()),
                _ => app.open.as_ref().map(|open| open.jid.clone()),
            };
            match looked_at {
                Some(jid) if jid.ends_with("@newsletter") => {
                    app.channel = Some(crate::channel::ChannelCard::loading(jid.clone()));
                    Outcome::Send(Command::ChannelInfo { id: jid })
                }
                // Anywhere else the same key lists the channels this account
                // follows, which is what a person looking for one needs next.
                _ => {
                    app.channels = Some(crate::channel::ChannelList::loading());
                    Outcome::Send(Command::ChannelDirectory {
                        view: Some("subscribed".into()),
                        query: None,
                        cursor: None,
                    })
                }
            }
        }
        KeyCode::Char('g') if ctrl => {
            // The card asks the daemon and shows what comes back; it never
            // claims a group before the server has described it. Which chat it
            // describes is the one being looked at - the row under the cursor in
            // the list, the open chat in the thread - not whatever was last
            // opened, which may be a different conversation entirely.
            let looked_at = match app.focus {
                Focus::List => app.selected_chat().map(|chat| chat.jid.clone()),
                _ => app.open.as_ref().map(|open| open.jid.clone()),
            };
            match looked_at {
                Some(jid) if jid.ends_with("@g.us") => {
                    app.group = Some(crate::group::GroupCard::loading(jid.clone()));
                    Outcome::Send(Command::GroupInfo { jid })
                }
                Some(_) => {
                    app.status = String::from("that is not a group");
                    Outcome::None
                }
                None => {
                    // With nothing to describe the same key offers to make one.
                    app.group_create = Some(crate::groupcreate::GroupCreate::new());
                    Outcome::None
                }
            }
        }
        KeyCode::Char('o') if ctrl && app.focus != Focus::List => {
            app.picker_for = crate::app::PickerFor::Send;
            app.picker = Some(crate::picker::Picker::open(crate::picker::Picker::starting_dir()));
            Outcome::None
        }
        KeyCode::Char('v') if ctrl => app.send_voice_note(),
        KeyCode::Char('l') if ctrl => {
            app.open_overlay(crate::overlay::Overlay::confirm_logout());
            Outcome::None
        }
        // d and c in the list are the destructive ones: both ask once.
        KeyCode::Char('d') if !ctrl && app.focus == Focus::List => app.on_delete(),
        KeyCode::Char('c') if !ctrl && app.focus == Focus::List => app.on_clear(),
        // b in the list blocks the chat under the cursor, after asking once.
        KeyCode::Char('b') if !ctrl && app.focus == Focus::List => app.on_block(),
        KeyCode::Char('p') if !ctrl && app.focus == Focus::List => {
            app.on_chat_change(crate::app::ChatChange::Pin)
        }
        KeyCode::Char('e') if !ctrl && app.focus == Focus::List => {
            app.on_chat_change(crate::app::ChatChange::Archive)
        }
        KeyCode::Char('m') if !ctrl && app.focus == Focus::List => {
            app.on_chat_change(crate::app::ChatChange::MuteForNow)
        }
        KeyCode::Char('M') if !ctrl && app.focus == Focus::List => {
            app.on_chat_change(crate::app::ChatChange::MuteAlways)
        }
        // n in the list starts a chat with a number that is not in the list:
        // the only way to reach somebody this account has never talked to.
        KeyCode::Char('n') if !ctrl && app.focus == Focus::List => {
            app.begin_new_chat();
            Outcome::None
        }
        // a in the list looks at the archived chats, and again goes back: an
        // archived chat is out of the inbox, so without this it is gone.
        KeyCode::Char('a') if !ctrl && app.focus == Focus::List => app.toggle_archived(),
        // u in the list puts the unread badge back, which is the one chat flag
        // that needs no second press: it changes nothing anybody else sees.
        KeyCode::Char('u') if !ctrl && app.focus == Focus::List => app.on_mark_unread(),
        // P in the list starts a poll in the selected chat. It is a capital
        // because a poll is rare, and a stray key should not open a form.
        KeyCode::Char('P') if !ctrl && app.focus == Focus::List => {
            app.begin_poll();
            Outcome::None
        }
        // t in the list sets how long the chat's messages last. WhatsApp takes
        // four answers and no others, so the key opens a short list rather than
        // asking for a number.
        KeyCode::Char('t') if !ctrl && app.focus == Focus::List => {
            // The chat is cloned out first: the arm writes to the app, and a row
            // borrowed from it cannot outlive that.
            let picked = app
                .selected_chat()
                .map(|chat| (chat.jid.clone(), chat.name.clone(), chat.ephemeral_secs));
            match picked {
                // A group knows its own timer, so the chooser asks the group
                // before it opens: a group on seven days should open on seven
                // days, not on "not told".
                Some((jid, name, _)) if jid.ends_with("@g.us") => {
                    app.pending_disappearing = Some((jid.clone(), name));
                    app.status = String::from("asking the group for its timer…");
                    Outcome::Send(Command::GroupInfo { jid })
                }
                // A one-to-one chat has no such answer from the library, but its
                // own row carries a timer when this device was told one. A row at
                // zero cannot say whether the timer is off or was never reported
                // here, so that case keeps saying it was not told rather than
                // showing "off" as if it were known.
                Some((jid, name, secs)) => {
                    let now = (secs > 0).then_some(secs);
                    app.disappearing = Some(crate::disappearing::DisappearingPicker::new(
                        jid, name, now,
                    ));
                    Outcome::None
                }
                None => {
                    app.status = String::from("pick a chat first");
                    Outcome::None
                }
            }
        }
        // A message the bridge confirmed with no id is still a message that went
        // out, but nothing that has to name it on the wire can work. The menu
        // leaves those rows out; these are the thread's own keys, and they are
        // the other way in, so they say why rather than sending an empty id.
        KeyCode::Char('s' | 'R' | 'J' | 'o' | 'p' | 'f')
            if app.focus == Focus::Thread
                && app
                    .cursor_message()
                    .map(|message| !crate::actions::names_a_wire_id(&message.id))
                    .unwrap_or(false) =>
        {
            app.status = String::from(
                "this message went out with no id, so it cannot be named to WhatsApp",
            );
            Outcome::None
        }
        // The thread's own keys come before the catch-all: a printable
        // character only goes to the box when nothing else claims it, and these
        // are the thread's. (s, R and f sat after the catch-all once, which made
        // them keys nobody could press.)
        KeyCode::Char('s') if !ctrl && app.focus == Focus::Thread => app.toggle_star(),
        KeyCode::Char('R') if !ctrl && app.focus == Focus::Thread => app.reply_to_cursor(),
        KeyCode::Char('J') if !ctrl && app.focus == Focus::Thread => app.jump_to_quote(),
        // G is the way back down: scrolling up anchors the view, and without
        // this a long scroll needs a page-down for every page scrolled.
        KeyCode::Char('G') if !ctrl && app.focus == Focus::Thread => app.jump_to_newest(),
        KeyCode::Char('o') if !ctrl && app.focus == Focus::Thread => app.fetch_media_cursor(),
        // p in a thread says a voice note has been played. A terminal cannot
        // hear one, so the person who listened is the one who says so.
        KeyCode::Char('p') if !ctrl && app.focus == Focus::Thread => app.mark_played_cursor(),
        // y sends a failed message's words again, the same as the menu's row, so
        // the key works wherever the cursor is.
        KeyCode::Char('y') if !ctrl && app.focus == Focus::Thread => {
            let failed = app
                .cursor_message()
                .filter(|message| message.from_me && message.ack == joney_protocol::Ack::Failed)
                .map(|message| message.id.clone());
            match failed {
                Some(id) => app.retry_failed(&id),
                None => {
                    app.status = String::from("only a message that failed can be sent again");
                    Outcome::None
                }
            }
        }
        KeyCode::Char('f') if !ctrl && app.focus == Focus::Thread => {
            // Forwarding sends the message itself, so the only choice is where
            // it goes, and the chooser is the chat list.
            match app.cursor_message() {
                Some(message) => {
                    let preview = message
                        .text
                        .clone()
                        .unwrap_or_else(|| String::from("this message"));
                    let picker = crate::forward::ForwardPicker::new(
                        app.chats.clone(),
                        message.id.clone(),
                        preview,
                    );
                    app.forward = Some(picker);
                    Outcome::None
                }
                None => {
                    app.status = String::from("no message under the cursor");
                    Outcome::None
                }
            }
        }
        // Enter on a message is the one key that puts what a person can do to
        // it in one place. In the box, Enter still sends.
        KeyCode::Enter if app.focus == Focus::Thread => match app.cursor_message() {
            Some(message) => {
                let preview = message
                    .text
                    .clone()
                    .unwrap_or_else(|| String::from("this message"));
                let mut menu = crate::actions::ActionsMenu::new(
                    message.id.clone(),
                    preview,
                    message.starred,
                );
                menu.mine = message.from_me;
                menu.quoted = message.reply_to.is_some();
                menu.copy = app.copy_target(&message.id);
                menu.remote = app.media_is_remote(&message.id);
                menu.poll = message.poll.is_some();
                menu.voice =
                    message.kind == joney_protocol::MessageKind::Voice && !message.from_me;
                menu.failed = message.from_me && message.ack == joney_protocol::Ack::Failed;
                app.actions = Some(menu);
                Outcome::None
            }
            None => {
                app.status = String::from("no message under the cursor");
                Outcome::None
            }
        },
        KeyCode::Char(c) if !ctrl => app.on_char(c),
        KeyCode::Backspace => app.on_backspace(),
        KeyCode::Enter => app.on_enter(),
        KeyCode::Esc => app.on_escape(),
        KeyCode::Down => app.on_down(),
        KeyCode::Up => app.on_up(),
        // A page at a time in the list; in a thread PageUp still asks for older
        // history, so only PageDown is the same key in both.
        KeyCode::PageUp if app.focus == Focus::List => app.on_page_up(),
        KeyCode::PageDown => app.on_page_down(),
        KeyCode::PageUp => app.on_load_older(),
        KeyCode::Char('r') if ctrl => app.on_mark_read(),
        // The thread's own cursor: a message at a time, which is what the
        // actions apply to. Scrolling stays on the arrows.
        KeyCode::Tab if app.focus == Focus::Thread => app.cursor_older(),
        KeyCode::BackTab if app.focus == Focus::Thread => app.cursor_newer(),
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

pub mod blocked;
pub mod channel;
pub mod index;
pub mod jump;
pub mod pairing;
pub mod disappearing;
pub mod poll_compose;
pub mod diagnostics;
pub mod actions;
pub mod react;
pub mod poll;
pub mod forward;
pub mod group;
pub mod groupcreate;
pub mod info;
pub mod labels;
pub mod overlay;
pub mod picker;
pub mod search;
pub mod settings;
pub mod starred;
pub mod status;
pub mod tile;
pub mod qr;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::PickerFor;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> TermEvent {
        TermEvent::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn a_group_card() -> App {
        let mut app = App::default();
        app.group = Some(crate::group::GroupCard::loading("1@g.us".into()));
        app
    }

    #[test]
    fn every_group_card_key_reaches_the_daemon() {
        // R: the people waiting to join.
        let mut app = a_group_card();
        match handle_key(&mut app, key(KeyCode::Char('R'))) {
            Some(Outcome::Send(Command::GroupRequests { jid })) => assert_eq!(jid, "1@g.us"),
            _ => panic!("R asks for the waiting list"),
        }

        // i: the invite link.
        let mut app = a_group_card();
        match handle_key(&mut app, key(KeyCode::Char('i'))) {
            Some(Outcome::Send(Command::GroupInvite { jid })) => assert_eq!(jid, "1@g.us"),
            _ => panic!("i asks for the invite link"),
        }

        // e: the member list, written to a file.
        let mut app = a_group_card();
        match handle_key(&mut app, key(KeyCode::Char('e'))) {
            Some(Outcome::Send(Command::GroupExportParticipants { jid })) => {
                assert_eq!(jid, "1@g.us")
            }
            _ => panic!("e writes the member list"),
        }

        // L twice: the lock, after asking once.
        let mut app = a_group_card();
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('L'))),
            Some(Outcome::None)
        ));
        match handle_key(&mut app, key(KeyCode::Char('L'))) {
            Some(Outcome::Send(Command::GroupSet { field, .. })) => {
                assert_eq!(field, joney_protocol::GroupField::Locked)
            }
            _ => panic!("the second L changes the lock"),
        }

        // v while numbers are being typed: the invite instead of the add.
        let mut app = a_group_card();
        if let Some(card) = &mut app.group {
            card.start_adding();
        }
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('v'))),
            Some(Outcome::None)
        ));
        assert!(
            app.group.as_ref().map(|card| card.add_with_invite).unwrap_or(false),
            "v switches the add to an invite"
        );
    }

    #[test]
    fn the_rest_of_the_group_card_keys_reach_the_daemon() {
        // J, M and A are the other three rules, and each asks once first.
        for (letter, field) in [
            ('J', joney_protocol::GroupField::JoinApproval),
            ('M', joney_protocol::GroupField::MemberAddMode),
            ('A', joney_protocol::GroupField::Announce),
        ] {
            let mut app = a_group_card();
            assert!(
                matches!(
                    handle_key(&mut app, key(KeyCode::Char(letter))),
                    Some(Outcome::None)
                ),
                "{letter} asks first"
            );
            match handle_key(&mut app, key(KeyCode::Char(letter))) {
                Some(Outcome::Send(Command::GroupSet { field: sent, .. })) => {
                    assert_eq!(sent, field, "{letter} changes its own rule")
                }
                _ => panic!("{letter} sends a rule change"),
            }
        }

        // r and p act on the member under the cursor, after asking once.
        let mut app = App::default();
        let mut card = crate::group::GroupCard::loading("1@g.us".into());
        let mut info = joney_protocol::GroupInfo {
            jid: "1@g.us".into(),
            name: "the group".into(),
            ..Default::default()
        };
        info.participants = vec![joney_protocol::GroupParticipant {
            jid: "9@s.whatsapp.net".into(),
            name: "Ravi".into(),
            is_admin: false,
            is_super_admin: false,
        }];
        info.participant_count = 1;
        card.set_info(info);
        app.group = Some(card);
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('r'))),
            Some(Outcome::None)
        ));
        match handle_key(&mut app, key(KeyCode::Char('r'))) {
            Some(Outcome::Send(Command::GroupRemove { participants, .. })) => {
                assert_eq!(participants, vec!["9@s.whatsapp.net".to_string()])
            }
            _ => panic!("the second r removes the member"),
        }
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('p'))),
            Some(Outcome::None)
        ));
        match handle_key(&mut app, key(KeyCode::Char('p'))) {
            Some(Outcome::Send(Command::GroupPromote { participants, .. })) => {
                assert_eq!(participants, vec!["9@s.whatsapp.net".to_string()])
            }
            _ => panic!("the second p promotes the member"),
        }

        // l twice leaves the group.
        let mut app = a_group_card();
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('l'))),
            Some(Outcome::None)
        ));
        match handle_key(&mut app, key(KeyCode::Char('l'))) {
            Some(Outcome::Send(Command::GroupLeave { jid })) => assert_eq!(jid, "1@g.us"),
            _ => panic!("the second l leaves the group"),
        }

        // a, n and t open a prompt rather than sending anything.
        let mut app = a_group_card();
        handle_key(&mut app, key(KeyCode::Char('a')));
        assert!(
            app.group.as_ref().and_then(|card| card.adding.clone()).is_some(),
            "a opens the numbers box"
        );
        let mut app = a_group_card();
        handle_key(&mut app, key(KeyCode::Char('n')));
        assert!(
            app.group.as_ref().and_then(|card| card.naming.clone()).is_some(),
            "n opens the name box"
        );
        let mut app = a_group_card();
        handle_key(&mut app, key(KeyCode::Char('t')));
        assert!(
            app.group
                .as_ref()
                .and_then(|card| card.topic_edit.clone())
                .is_some(),
            "t opens the topic box"
        );
    }

    #[test]
    fn the_join_request_keys_reach_the_daemon() {
        let mut app = App::default();
        let mut card = crate::group::GroupCard::loading("1@g.us".into());
        card.set_requests(vec![joney_protocol::GroupParticipant {
            jid: "9@s.whatsapp.net".into(),
            name: "Ravi".into(),
            is_admin: false,
            is_super_admin: false,
        }]);
        app.group = Some(card);
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('y'))),
            Some(Outcome::None)
        ));
        match handle_key(&mut app, key(KeyCode::Char('y'))) {
            Some(Outcome::Send(Command::GroupRequest {
                participant,
                approve,
                ..
            })) => {
                assert_eq!(participant, "9@s.whatsapp.net");
                assert!(approve, "y lets them in");
            }
            _ => panic!("the second y lets them in"),
        }
    }

    #[test]
    fn every_list_key_for_a_chat_flag_reaches_the_daemon() {
        fn app_with_one_chat() -> App {
            let mut app = App::default();
            app.chats = vec![joney_protocol::Chat {
                jid: "c@s.whatsapp.net".into(),
                name: "Meera".into(),
                ..Default::default()
            }];
            app.selected = 0;
            app.focus = Focus::List;
            app
        }
        for (letter, expected) in [
            ('p', "pin"),
            ('e', "archive"),
            ('m', "mute"),
            ('M', "mute"),
        ] {
            let mut app = app_with_one_chat();
            assert!(
                matches!(
                    handle_key(&mut app, key(KeyCode::Char(letter))),
                    Some(Outcome::None)
                ),
                "{letter} asks first"
            );
            let sent = handle_key(&mut app, key(KeyCode::Char(letter)));
            let named = match sent {
                Some(Outcome::Send(Command::Pin { .. })) => "pin",
                Some(Outcome::Send(Command::Archive { .. })) => "archive",
                Some(Outcome::Send(Command::Mute { .. })) => "mute",
                _ => panic!("{letter} sent something other than a chat flag"),
            };
            assert_eq!(named, expected, "{letter} sends the flag it names");
        }
    }

    #[test]
    fn the_day_box_waits_for_a_thread_to_jump_in() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: "a@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        });
        app.focus = Focus::List;

        assert!(matches!(
            handle_key(
                &mut app,
                TermEvent::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL)),
            ),
            Some(Outcome::None)
        ));
        assert!(app.jump.is_none(), "no box for a thread that is not on screen");
        assert!(
            app.status.contains("open the chat"),
            "and the line says what it needs: {}",
            app.status
        );

        // In the thread it opens the box.
        app.focus = Focus::Thread;
        assert!(matches!(
            handle_key(
                &mut app,
                TermEvent::Key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL)),
            ),
            Some(Outcome::None)
        ));
        assert!(app.jump.is_some(), "the box is up in the thread");
    }

    #[test]
    fn the_channel_key_opens_the_channel_under_the_cursor() {
        let mut app = App::default();
        app.chats = vec![
            joney_protocol::Chat {
                jid: "919999999999@s.whatsapp.net".into(),
                name: "Meera".into(),
                last_message_at: 20,
                ..Default::default()
            },
            joney_protocol::Chat {
                jid: "120363000000000001@newsletter".into(),
                name: "A channel".into(),
                last_message_at: 10,
                ..Default::default()
            },
        ];
        app.selected = 1;
        app.focus = Focus::List;

        match handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL)),
        ) {
            Some(Outcome::Send(Command::ChannelInfo { id })) => {
                assert_eq!(id, "120363000000000001@newsletter", "the row's channel")
            }
            _ => panic!("the channel under the cursor is described"),
        }

        // On a person's row there is no channel to describe, so the same key
        // lists the ones this account follows. The card that opened owns the
        // keyboard until it is closed, so it is closed first.
        app.channel = None;
        app.selected = 0;
        match handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL)),
        ) {
            Some(Outcome::Send(Command::ChannelDirectory { .. })) => {}
            _ => panic!("with no channel under the cursor the list is offered"),
        }
    }

    #[test]
    fn the_admin_key_demotes_an_admin_after_asking_once() {
        let mut app = App::default();
        let mut card = crate::group::GroupCard::loading("1@g.us".into());
        let mut info = joney_protocol::GroupInfo {
            jid: "1@g.us".into(),
            name: "the group".into(),
            ..Default::default()
        };
        info.participants = vec![joney_protocol::GroupParticipant {
            jid: "9@s.whatsapp.net".into(),
            name: "Ravi".into(),
            is_admin: true,
            is_super_admin: false,
        }];
        info.participant_count = 1;
        card.set_info(info);
        app.group = Some(card);

        assert!(
            matches!(
                handle_key(&mut app, key(KeyCode::Char('p'))),
                Some(Outcome::None)
            ),
            "the first p only asks, because taking someone's admin away is not a slip"
        );
        match handle_key(&mut app, key(KeyCode::Char('p'))) {
            Some(Outcome::Send(Command::GroupDemote { jid, participants })) => {
                assert_eq!(jid, "1@g.us");
                assert_eq!(
                    participants,
                    vec!["9@s.whatsapp.net".to_string()],
                    "the admin under the cursor is the one demoted"
                );
            }
            _ => panic!("the second p demotes the admin"),
        }
    }

    fn ctrl_key(c: char) -> TermEvent {
        TermEvent::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
    }

    #[test]
    fn a_starts_the_add_prompt_and_enter_adds_the_number_that_was_typed() {
        let mut app = a_group_card();
        assert!(
            matches!(
                handle_key(&mut app, key(KeyCode::Char('a'))),
                Some(Outcome::None)
            ),
            "a opens the numbers prompt and sends nothing yet"
        );
        for c in "9876543210".chars() {
            assert!(matches!(
                handle_key(&mut app, key(KeyCode::Char(c))),
                Some(Outcome::None)
            ));
        }
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::GroupAdd {
                jid,
                participants,
                send_invite,
            })) => {
                assert_eq!(jid, "1@g.us");
                assert_eq!(participants.len(), 1, "one number typed is one person");
                assert!(
                    participants[0].contains("9876543210"),
                    "and it is the number that was typed, got {:?}",
                    participants
                );
                assert!(!send_invite, "the plain add carries no invite");
            }
            _ => panic!("enter adds the number that was typed"),
        }
    }

    #[test]
    fn v_before_enter_sends_the_group_link_instead_of_an_add() {
        let mut app = a_group_card();
        handle_key(&mut app, key(KeyCode::Char('a')));
        for c in "9876543210".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        handle_key(&mut app, key(KeyCode::Char('v')));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::GroupInvitePeople { jid, participants })) => {
                assert_eq!(jid, "1@g.us");
                assert_eq!(participants.len(), 1, "the link goes to the number typed");
            }
            _ => panic!("with the invite chosen, enter sends the group link"),
        }
    }

    #[test]
    fn ctrl_t_and_enter_posts_the_status_that_was_typed() {
        let mut app = a_thread_with_one_message();
        app.focus = Focus::List;
        assert!(
            matches!(handle_key(&mut app, ctrl_key('t')), Some(Outcome::None)),
            "ctrl-t opens the status composer and posts nothing by itself"
        );
        assert!(
            app.status_composer.is_some(),
            "the composer is open, so the next keys are its own"
        );
        // The first letter of the sentence is a letter, not a command.
        handle_key(&mut app, key(KeyCode::Char('a')));
        assert_eq!(
            app.status_composer.as_ref().map(|c| c.text.as_str()),
            Some("a"),
            "a types the letter a instead of opening the file picker"
        );
        for c in "t the shop".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::SendStatus { kind, text, path, .. })) => {
                assert_eq!(kind, joney_protocol::StatusKind::Text);
                assert_eq!(text.as_deref(), Some("at the shop"));
                assert!(path.is_none(), "a text status carries no file");
            }
            _ => panic!("enter posts the status"),
        }
        assert!(app.status_composer.is_none(), "and the composer closes");
        assert!(
            app.pending_status.is_some(),
            "with the post tracked until the daemon answers"
        );
    }

    #[test]
    fn enter_on_an_empty_status_keeps_the_composer_open() {
        let mut app = a_thread_with_one_message();
        app.focus = Focus::List;
        handle_key(&mut app, ctrl_key('t'));
        assert!(app.status_composer.is_some(), "the composer is open");
        assert!(
            matches!(
                handle_key(&mut app, key(KeyCode::Enter)),
                Some(Outcome::None)
            ),
            "an empty status is not posted"
        );
        let composer = app
            .status_composer
            .as_ref()
            .expect("the composer stays where it is");
        assert!(
            !composer.can_post(),
            "and it cannot post until there is something to say"
        );
    }

    fn a_channel_card() -> App {
        let mut app = App::default();
        app.channel = Some(crate::channel::ChannelCard::loading("1203630@newsletter".into()));
        app
    }

    #[test]
    fn f_follows_a_channel_after_asking_once_and_u_unfollows_it() {
        let mut app = a_channel_card();
        assert!(
            matches!(
                handle_key(&mut app, key(KeyCode::Char('f'))),
                Some(Outcome::None)
            ),
            "the first f only asks"
        );
        match handle_key(&mut app, key(KeyCode::Char('f'))) {
            Some(Outcome::Send(Command::ChannelFollow { id, on })) => {
                assert_eq!(id, "1203630@newsletter");
                assert!(on, "the second f follows");
            }
            _ => panic!("the second f follows the channel"),
        }

        let mut app = a_channel_card();
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('u'))),
            Some(Outcome::None)
        ));
        match handle_key(&mut app, key(KeyCode::Char('u'))) {
            Some(Outcome::Send(Command::ChannelFollow { id, on })) => {
                assert_eq!(id, "1203630@newsletter");
                assert!(!on, "the second u stops following it");
            }
            _ => panic!("the second u unfollows the channel"),
        }
    }

    /// The pairing screen's other way in, the one WhatsApp Web also has: p, the
    /// number, enter. The daemon is asked for a code, and a number too short to
    /// be one is refused rather than sent.
    #[test]
    fn pairing_by_phone_asks_for_a_code_for_the_number_typed() {
        let code_offer = || {
            crate::pairing::PairingScreen::new(
                &joney_protocol::Pairing::QrCode {
                    code: String::from("2@abcdefghij,ABCDEFGHIJ,0123456789"),
                    expires_in: 30,
                },
                std::time::Instant::now(),
            )
        };

        let mut app = App::default();
        app.pairing = code_offer();
        handle_key(&mut app, key(KeyCode::Char('p')));
        for digit in "919999999999".chars() {
            handle_key(&mut app, key(KeyCode::Char(digit)));
        }
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::AccountLoginCode { phone, .. })) => {
                assert_eq!(phone, "919999999999");
            }
            _ => panic!("enter asks for a code for that number"),
        }

        // A number that cannot be a whole one is not asked about.
        let mut short = App::default();
        short.pairing = code_offer();
        handle_key(&mut short, key(KeyCode::Char('p')));
        handle_key(&mut short, key(KeyCode::Char('9')));
        assert!(
            matches!(handle_key(&mut short, key(KeyCode::Enter)), Some(Outcome::None)),
            "a number that short is not sent"
        );
        assert!(short.status.contains("whole number"), "{}", short.status);

        // Escape gives up the number first, and the screen stays the way in.
        assert!(matches!(
            handle_key(&mut short, key(KeyCode::Esc)),
            Some(Outcome::None)
        ));
        assert!(short.pairing.is_some(), "the screen is still up");
        assert_eq!(
            short
                .pairing
                .as_ref()
                .map(|screen| screen.phone_entry.clone()),
            Some(String::new()),
            "and the half typed number is gone"
        );
    }

    #[test]
    fn m_mutes_a_channel_after_asking_once() {
        let mut app = a_channel_card();
        assert!(
            matches!(
                handle_key(&mut app, key(KeyCode::Char('m'))),
                Some(Outcome::None)
            ),
            "the first m only asks"
        );
        match handle_key(&mut app, key(KeyCode::Char('m'))) {
            Some(Outcome::Send(Command::ChannelMute { id, on })) => {
                assert_eq!(id, "1203630@newsletter");
                assert!(on, "a channel whose mute state is unknown is muted, not unmuted");
            }
            _ => panic!("the second m mutes the channel"),
        }
    }

    #[test]
    fn n_in_the_channel_list_asks_for_a_name_and_enter_creates_it() {
        let mut app = App::default();
        app.channels = Some(crate::channel::ChannelList::loading());
        assert!(
            matches!(
                handle_key(&mut app, key(KeyCode::Char('n'))),
                Some(Outcome::None)
            ),
            "n opens the name prompt and creates nothing yet"
        );
        for c in "the workshop".chars() {
            assert!(matches!(
                handle_key(&mut app, key(KeyCode::Char(c))),
                Some(Outcome::None)
            ));
        }
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::ChannelCreate { name, description })) => {
                assert_eq!(name, "the workshop", "the channel is made with the name typed");
                assert!(
                    description.is_none(),
                    "and nothing it was never asked for"
                );
            }
            _ => panic!("enter creates the channel that was named"),
        }
        assert!(
            app.channels
                .as_ref()
                .map(|list| list.creating.is_none())
                .unwrap_or(false),
            "and the prompt closes"
        );
    }

    #[test]
    fn each_panel_opens_with_the_command_that_fills_it() {
        // Ctrl-N is the way in to pairing, and the pairing screen is what comes up.
        let mut app = App::default();
        match handle_key(&mut app, ctrl_key('n')) {
            Some(Outcome::Send(Command::AccountLoginQr { .. })) => {}
            _ => panic!("ctrl-n asks for a pairing code"),
        }
        assert!(
            app.status.contains("getting a code"),
            "and the screen says what it is waiting for, got {:?}",
            app.status
        );

        let mut app = a_thread_with_one_message();
        app.focus = Focus::List;
        match handle_key(&mut app, ctrl_key('x')) {
            Some(Outcome::Send(Command::BlocklistList)) => {}
            _ => panic!("ctrl-x asks for the blocklist"),
        }
        assert!(app.blocked.is_some(), "and the list is up to be filled");

        let mut app = a_thread_with_one_message();
        app.focus = Focus::List;
        match handle_key(&mut app, ctrl_key('s')) {
            Some(Outcome::Send(Command::StarredList { limit })) => {
                assert_eq!(limit, 100, "the starred list is asked for in one page")
            }
            _ => panic!("ctrl-s asks for the starred list"),
        }
        assert!(app.starred.is_some());

        let mut app = a_thread_with_one_message();
        app.focus = Focus::List;
        match handle_key(&mut app, ctrl_key('d')) {
            Some(Outcome::Send(Command::DaemonStatus)) => {}
            _ => panic!("ctrl-d asks the daemon how it is"),
        }
        assert!(app.diagnostics.is_some(), "and the card is up");
    }

    #[test]
    fn a_fresh_screen_asks_for_the_things_it_draws() {
        let asked = App::startup_commands();
        let asks = |name: &str| {
            asked
                .iter()
                .any(|c| format!("{c:?}").starts_with(name))
        };
        assert!(
            asks("Subscribe"),
            "a fresh screen listens for pushes, or nothing it draws ever changes"
        );
        assert!(
            asks("AccountList"),
            "and it asks which device it is speaking for"
        );
        assert!(
            asks("LabelsList"),
            "and for the labels the list draws on its rows"
        );
        assert!(
            asks("ChatsList"),
            "and for the chats themselves"
        );
    }

    #[test]
    fn confirming_the_logout_overlay_unlinks_the_device_and_says_so() {
        let mut app = a_thread_with_one_message();
        app.focus = Focus::List;
        assert!(
            matches!(handle_key(&mut app, ctrl_key('l')), Some(Outcome::None)),
            "ctrl-l opens the overlay and unlinks nothing by itself"
        );
        assert!(app.overlay.is_some(), "the overlay is up, asking first");

        // Enter on the default answer closes the question and unlinks nothing,
        // because the default is no.
        assert!(
            matches!(handle_key(&mut app, key(KeyCode::Enter)), Some(Outcome::None)),
            "enter on no unlinks nothing"
        );
        assert!(
            app.overlay.is_none(),
            "and the question closes, having accepted nothing"
        );

        // Asked again, answered yes: now it unlinks.
        assert!(matches!(
            handle_key(&mut app, ctrl_key('l')),
            Some(Outcome::None)
        ));
        assert!(
            matches!(
                handle_key(&mut app, key(KeyCode::Char('y'))),
                Some(Outcome::None)
            ),
            "y moves the answer to yes and unlinks nothing yet"
        );
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::AccountLogout { .. })) => {}
            _ => panic!("enter on yes unlinks the device"),
        }
        assert!(app.overlay.is_none(), "and the overlay closes behind it");
        assert!(
            app.status.contains("unlinking"),
            "and the screen says what it is doing, got {:?}",
            app.status
        );
    }

    #[test]
    fn the_group_key_describes_the_chat_the_cursor_is_on() {
        let mut app = App::default();
        app.chats = vec![
            joney_protocol::Chat {
                jid: "919999999999@s.whatsapp.net".into(),
                name: "Meera".into(),
                last_message_at: 20,
                ..Default::default()
            },
            joney_protocol::Chat {
                jid: "120363000000000000@g.us".into(),
                name: "The group".into(),
                last_message_at: 10,
                ..Default::default()
            },
        ];
        app.selected = 0;
        app.focus = Focus::List;

        // The row under the cursor is a person, so there is nothing to describe
        // and it says so rather than describing the group behind it.
        assert!(matches!(
            handle_key(
                &mut app,
                TermEvent::Key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL)),
            ),
            Some(Outcome::None)
        ));
        assert!(app.group.is_none());
        assert!(app.status.contains("not a group"), "{}", app.status);

        // On the group's row it asks about that group.
        app.selected = 1;
        match handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL)),
        ) {
            Some(Outcome::Send(Command::GroupInfo { jid })) => {
                assert_eq!(jid, "120363000000000000@g.us")
            }
            _ => panic!("the group under the cursor is described"),
        }
    }

    #[test]
    fn the_info_key_in_the_list_says_which_chat_it_needs() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: "a@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.focus = Focus::List;

        assert!(matches!(
            handle_key(
                &mut app,
                TermEvent::Key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::CONTROL)),
            ),
            Some(Outcome::None)
        ));
        assert!(
            app.info.is_none(),
            "no card about a message that is not on screen"
        );
        assert!(
            app.status.contains("open the chat"),
            "and the line says what it needs: {}",
            app.status
        );

        // In the thread it opens the card for the message under the cursor.
        app.focus = Focus::Thread;
        match handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::CONTROL)),
        ) {
            Some(Outcome::Send(Command::MessageInfo { message_id, .. })) => {
                assert_eq!(message_id, "m1")
            }
            _ => panic!("the thread's cursor is what info is about"),
        }
    }

    #[test]
    fn the_read_key_in_the_list_marks_the_chat_under_the_cursor() {
        let mut app = App::default();
        let mut one = joney_protocol::Chat {
            jid: "a@s.whatsapp.net".into(),
            name: "Meera".into(),
            last_message_at: 20,
            ..Default::default()
        };
        one.unread = true;
        one.unread_count = Some(2);
        let mut two = joney_protocol::Chat {
            jid: "b@s.whatsapp.net".into(),
            name: "Ravi".into(),
            last_message_at: 10,
            ..Default::default()
        };
        two.unread = true;
        two.unread_count = Some(3);
        app.chats = vec![one, two];
        // A chat is open from before, and it is not the one under the cursor.
        app.open = Some(crate::app::OpenChat {
            jid: "b@s.whatsapp.net".into(),
            name: "Ravi".into(),
            ..Default::default()
        });
        app.selected = 0;
        app.focus = Focus::List;

        match handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)),
        ) {
            Some(Outcome::Send(Command::MarkRead { chat_jid, .. })) => {
                assert_eq!(chat_jid, "a@s.whatsapp.net", "the chat under the cursor");
            }
            _ => panic!("ctrl-r marks the chat under the cursor read"),
        }
        assert!(!app.chats[0].unread, "and its badge goes");
        assert!(
            app.chats[1].unread,
            "the other chat is left as it was: the cursor was not on it"
        );
    }

    #[test]
    fn a_page_key_moves_the_list_a_screen_at_a_time() {
        let mut app = App::default();
        app.chats = (0..15)
            .map(|i| joney_protocol::Chat {
                jid: format!("{i}@s.whatsapp.net"),
                name: format!("chat {i}"),
                last_message_at: i,
                ..Default::default()
            })
            .collect();
        app.focus = Focus::List;

        assert!(matches!(
            handle_key(&mut app, key(KeyCode::PageDown)),
            Some(Outcome::None)
        ));
        assert_eq!(app.selected, 10, "page down is a screen of rows");
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::PageUp)),
            Some(Outcome::None)
        ));
        assert_eq!(app.selected, 0, "page up comes back");
    }

    #[test]
    fn the_arrow_keys_move_the_caret_in_the_box() {
        let mut app = App::default();
        app.focus = Focus::Composer;
        for c in "abc".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        assert_eq!(app.composer_caret, 3);

        handle_key(&mut app, key(KeyCode::Left));
        handle_key(&mut app, key(KeyCode::Left));
        assert_eq!(app.composer_caret, 1, "left moves the caret, not the focus");
        assert_eq!(app.focus, Focus::Composer);

        handle_key(&mut app, key(KeyCode::Char('Z')));
        assert_eq!(app.composer, "aZbc", "the letter lands at the caret");

        handle_key(&mut app, key(KeyCode::Home));
        assert_eq!(app.composer_caret, 0);
        handle_key(&mut app, key(KeyCode::End));
        assert_eq!(app.composer_caret, 4);
    }

    #[test]
    fn a_number_typed_into_the_new_chat_box_opens_that_chat() {
        let mut app = App::default();
        app.focus = Focus::List;

        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('n'))),
            Some(Outcome::None)
        ));
        assert_eq!(app.new_chat.as_deref(), Some(""), "the box is up and empty");

        // The separators people type are dropped rather than making the number
        // wrong.
        for c in "+91 98765-43210".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        assert_eq!(app.new_chat.as_deref(), Some("919876543210"));
        assert!(
            app.status.contains("+919876543210"),
            "the line shows the number being typed: {}",
            app.status
        );

        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::LoadMessages { chat_jid, .. })) => {
                assert_eq!(chat_jid, "919876543210@s.whatsapp.net");
            }
            _ => panic!("enter opens the chat with that number"),
        }
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(open.jid, "919876543210@s.whatsapp.net");
        assert_eq!(open.name, "+919876543210");
        assert!(app.new_chat.is_none(), "the box closes once the chat opens");
    }

    #[test]
    fn a_number_that_is_too_short_says_so_and_keeps_the_box() {
        let mut app = App::default();
        app.focus = Focus::List;
        handle_key(&mut app, key(KeyCode::Char('n')));
        for c in "12345".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Some(Outcome::None)
        ));
        assert_eq!(
            app.new_chat.as_deref(),
            Some("12345"),
            "the box stays up with what was typed"
        );
        assert!(
            app.status.contains("not a number yet"),
            "and says why: {}",
            app.status
        );

        // Escape leaves without opening anything.
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Esc)),
            Some(Outcome::None)
        ));
        assert!(app.new_chat.is_none());
    }

    #[test]
    fn the_newest_key_brings_a_scrolled_thread_back_to_the_bottom() {
        let mut app = App::default();
        let mut messages = Vec::new();
        for i in 0..6 {
            let mut message =
                joney_protocol::Message::new(format!("m{i}"), "c@s.whatsapp.net", i as i64);
            message.text = Some(format!("message {i}"));
            messages.push(message);
        }
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages,
            ..Default::default()
        });
        app.focus = Focus::Thread;
        {
            let mut view = app.view.borrow_mut();
            view.from_bottom = 40;
            view.anchor = Some(("m0".into(), 0));
        }

        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('G'))),
            Some(Outcome::None)
        ));
        let view = app.view.borrow();
        assert_eq!(view.from_bottom, 0, "the newest line is the view again");
        assert!(view.anchor.is_none(), "and nothing holds it up");
        drop(view);
        assert_eq!(
            app.cursor.as_deref(),
            Some("m5"),
            "the cursor is on the newest message"
        );
    }

    #[test]
    fn the_archived_key_asks_for_the_archive_and_then_for_the_inbox() {
        let mut app = App::default();
        app.focus = Focus::List;

        match handle_key(&mut app, key(KeyCode::Char('a'))) {
            Some(Outcome::Send(Command::ChatsList { archived })) => {
                assert!(archived, "the first press asks for the archive");
            }
            _ => panic!("a asks for the archived chats"),
        }
        assert!(app.show_archived, "and the list knows which view it is in");
        assert!(app.status.contains("archived"), "{}", app.status);

        match handle_key(&mut app, key(KeyCode::Char('a'))) {
            Some(Outcome::Send(Command::ChatsList { archived })) => {
                assert!(!archived, "the second press asks for the inbox again");
            }
            _ => panic!("a goes back to the inbox"),
        }
        assert!(!app.show_archived);
    }

    #[test]
    fn the_unread_key_marks_the_chat_under_the_cursor_and_needs_no_second_press() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        }];
        app.selected = 0;
        app.focus = Focus::List;

        match handle_key(&mut app, key(KeyCode::Char('u'))) {
            Some(Outcome::Send(Command::MarkUnread { chat_jid })) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net", "the chat under the cursor");
            }
            _ => panic!("u sends the chat under the cursor as unread"),
        }
        assert!(app.status.contains("marked unread"), "{}", app.status);

        // With nothing selected there is no chat to mark, and it says so.
        let mut empty = App::default();
        empty.focus = Focus::List;
        assert!(matches!(
            handle_key(&mut empty, key(KeyCode::Char('u'))),
            Some(Outcome::None)
        ));
        assert!(empty.status.contains("pick a chat"), "{}", empty.status);
    }

    #[test]
    fn every_thread_key_reaches_the_app() {
        fn app_in_a_thread() -> App {
            let mut app = App::default();
            let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
            message.text = Some("the thing I said".into());
            app.open = Some(crate::app::OpenChat {
                jid: "c@s.whatsapp.net".into(),
                name: "Meera".into(),
                messages: vec![message],
                ..Default::default()
            });
            app.cursor = Some("m1".into());
            app.focus = Focus::Thread;
            app
        }

        // s: the star, which is a command about the message under the cursor.
        let mut app = app_in_a_thread();
        assert!(
            matches!(
                handle_key(&mut app, key(KeyCode::Char('s'))),
                Some(Outcome::Send(_))
            ),
            "s asks the daemon to star the message"
        );

        // R: a reply waiting in the box.
        let mut app = app_in_a_thread();
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('R'))),
            Some(Outcome::None)
        ));
        assert_eq!(app.reply_to.as_deref(), Some("m1"), "R quotes the message");

        // f: the chooser for where it goes.
        let mut app = app_in_a_thread();
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('f'))),
            Some(Outcome::None)
        ));
        assert!(app.forward.is_some(), "f opens the chooser");
    }

    #[test]
    fn enter_on_a_message_opens_the_menu_and_its_keys_act() {
        fn app_in_a_thread() -> App {
            let mut app = App::default();
            let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
            message.text = Some("the thing I said".into());
            app.open = Some(crate::app::OpenChat {
                jid: "c@s.whatsapp.net".into(),
                name: "Meera".into(),
                messages: vec![message],
                ..Default::default()
            });
            app.cursor = Some("m1".into());
            app.focus = Focus::Thread;
            app
        }

        // Enter opens it on the message under the cursor.
        let mut app = app_in_a_thread();
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Some(Outcome::None)
        ));
        let menu = app.actions.as_ref().expect("the menu is up");
        assert_eq!(menu.message_id, "m1");
        assert_eq!(menu.preview, "the thing I said");

        // c hands the text to the terminal's clipboard, and says so in a note
        // rather than on the line: the line may be carrying a failure the person
        // still has to read, and a copy is not worth losing it.
        app.status = String::from("not sent \u{00b7} the network is down");
        match handle_key(&mut app, key(KeyCode::Char('c'))) {
            Some(Outcome::Copy(text)) => assert_eq!(text, "the thing I said"),
            _ => panic!("c copies the message's own text"),
        }
        assert!(app.actions.is_none(), "the menu closes on the choice");
        assert!(
            app.status.contains("not sent"),
            "the copy leaves the line alone: {}",
            app.status
        );
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.text == "copied 16 characters"),
            "the copy is said in a note: {:?}",
            app.toasts
        );

        // r is the same thing the thread's R does.
        let mut app = app_in_a_thread();
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('r'))),
            Some(Outcome::None)
        ));
        assert_eq!(app.reply_to.as_deref(), Some("m1"));
        assert_eq!(app.focus, Focus::Composer);

        // i asks the daemon for the message's info.
        let mut app = app_in_a_thread();
        handle_key(&mut app, key(KeyCode::Enter));
        match handle_key(&mut app, key(KeyCode::Char('i'))) {
            Some(Outcome::Send(Command::MessageInfo { message_id, .. })) => {
                assert_eq!(message_id, "m1")
            }
            _ => panic!("i asks for the message info"),
        }

        // f opens the forward chooser, and escape closes the menu without doing
        // anything.
        let mut app = app_in_a_thread();
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('f'))),
            Some(Outcome::None)
        ));
        assert!(app.forward.is_some(), "f opens the chooser");

        let mut app = app_in_a_thread();
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Esc)),
            Some(Outcome::None)
        ));
        assert!(app.actions.is_none(), "escape closes the menu");
        assert_eq!(app.reply_to, None, "and does nothing else");
    }

    #[test]
    fn deleting_a_message_asks_once_and_then_sends_it() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        message.text = Some("the thing I said".into());
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.focus = Focus::Thread;

        handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('d'))),
            Some(Outcome::None)
        ));
        assert!(
            app.actions.as_ref().map(|menu| menu.confirm).unwrap_or(false),
            "the first press asks, and the menu stays up"
        );
        match handle_key(&mut app, key(KeyCode::Char('d'))) {
            Some(Outcome::Send(Command::DeleteLocal {
                chat_jid,
                message_id,
            })) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net");
                assert_eq!(message_id, "m1");
            }
            _ => panic!("the second press deletes it from this device"),
        }
        assert!(app.actions.is_none(), "the menu closes on the choice");
    }

    #[test]
    fn taking_a_message_back_asks_once_and_then_sends_it() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        message.text = Some("the thing I said".into());
        message.from_me = true;
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.focus = Focus::Thread;

        handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('x'))),
            Some(Outcome::None)
        ));
        assert!(
            app.actions.as_ref().map(|menu| menu.confirm).unwrap_or(false),
            "the first press asks, and the menu stays up"
        );
        match handle_key(&mut app, key(KeyCode::Char('x'))) {
            Some(Outcome::Send(Command::Revoke {
                chat_jid,
                message_id,
            })) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net");
                assert_eq!(message_id, "m1");
            }
            _ => panic!("the second press takes it back for everyone"),
        }
        assert!(app.actions.is_none(), "the menu closes on the choice");
    }

    fn a_thread_with_one_message() -> App {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        message.text = Some("the thing I said".into());
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.focus = Focus::Thread;
        app
    }

    fn a_poll_message() -> App {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        message.kind = joney_protocol::MessageKind::Poll;
        message.poll = Some(joney_protocol::Poll {
            question: String::from("where do we eat"),
            options: vec![
                joney_protocol::PollOption {
                    name: String::from("thai"),
                    votes: 2,
                    voters: None,
                },
                joney_protocol::PollOption {
                    name: String::from("dosa"),
                    votes: 1,
                    voters: None,
                },
            ],
            max_answers: 1,
            my_votes: Vec::new(),
        });
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.focus = Focus::Thread;
        app
    }

    #[test]
    fn voting_on_a_poll_sends_the_answer_that_was_picked() {
        let mut app = a_poll_message();
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('v'))),
            Some(Outcome::None)
        ));
        assert!(app.poll.is_some(), "the picker is up");
        assert!(app.actions.is_none(), "and the menu handed over");

        handle_key(&mut app, key(KeyCode::Down));
        handle_key(&mut app, key(KeyCode::Char(' ')));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::PollVote {
                chat_jid,
                message_id,
                options,
            })) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net");
                assert_eq!(message_id, "m1");
                assert_eq!(options, vec![String::from("dosa")]);
            }
            _ => panic!("enter sends the vote"),
        }
        assert!(app.poll.is_none(), "the picker closes on the choice");
    }

    #[test]
    fn pressing_enter_with_nothing_picked_takes_the_vote_back() {
        let mut app = a_poll_message();
        handle_key(&mut app, key(KeyCode::Enter));
        handle_key(&mut app, key(KeyCode::Char('v')));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::PollVote { options, .. })) => {
                assert!(options.is_empty(), "an empty vote withdraws it");
            }
            _ => panic!("enter sends an empty vote"),
        }
        assert!(app.status.contains("taking the vote back"), "{}", app.status);
    }

    #[test]
    fn the_menu_offers_a_played_receipt_only_for_somebody_elses_voice_note() {
        let mut app = App::default();
        let mut note = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        note.kind = joney_protocol::MessageKind::Voice;
        let mut mine = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 2);
        mine.kind = joney_protocol::MessageKind::Voice;
        mine.from_me = true;
        let mut photo = joney_protocol::Message::new("m3", "c@s.whatsapp.net", 3);
        photo.kind = joney_protocol::MessageKind::Image;
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![note, mine, photo],
            ..Default::default()
        });
        app.focus = Focus::Thread;

        // On somebody else's voice note the row is there, and choosing it sends
        // the receipt.
        app.cursor = Some("m1".into());
        handle_key(&mut app, key(KeyCode::Enter));
        let menu = app.actions.as_ref().expect("the menu opened");
        assert!(
            menu.rows().contains(&crate::actions::Action::Played),
            "a voice note from somebody else offers it"
        );
        match handle_key(&mut app, key(KeyCode::Char('p'))) {
            Some(Outcome::Send(Command::MarkPlayed { message_id, .. })) => {
                assert_eq!(message_id, "m1")
            }
            _ => panic!("choosing the row sends the played receipt"),
        }

        // On this account's own voice note, and on a photo, it is not offered.
        for id in ["m2", "m3"] {
            app.cursor = Some(id.into());
            handle_key(&mut app, key(KeyCode::Enter));
            let menu = app.actions.as_ref().expect("the menu opened");
            assert!(
                !menu.rows().contains(&crate::actions::Action::Played),
                "{id} does not offer a played receipt"
            );
            handle_key(&mut app, key(KeyCode::Esc));
        }
    }

    #[test]
    fn p_on_a_voice_note_says_it_was_played() {
        let mut app = App::default();
        let mut note = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        note.kind = joney_protocol::MessageKind::Voice;
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![note],
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.focus = Focus::Thread;

        match handle_key(&mut app, key(KeyCode::Char('p'))) {
            Some(Outcome::Send(Command::MarkPlayed {
                chat_jid,
                message_id,
            })) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net");
                assert_eq!(message_id, "m1");
            }
            _ => panic!("p says the voice note was played"),
        }
        assert!(app.status.contains("played"), "{}", app.status);
    }

    #[test]
    fn p_is_refused_for_anything_that_is_not_somebody_elses_voice_note() {
        let mut app = App::default();
        let mut mine = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        mine.kind = joney_protocol::MessageKind::Voice;
        mine.from_me = true;
        let mut photo = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 2);
        photo.kind = joney_protocol::MessageKind::Image;
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![mine, photo],
            ..Default::default()
        });
        app.focus = Focus::Thread;

        app.cursor = Some("m1".into());
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('p'))),
            Some(Outcome::None)
        ));
        assert!(app.status.contains("yours"), "{}", app.status);

        app.cursor = Some("m2".into());
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('p'))),
            Some(Outcome::None)
        ));
        assert!(
            app.status.contains("not a voice note"),
            "{}",
            app.status
        );
    }

    #[test]
    fn o_fetches_a_photo_that_is_not_on_this_device_yet() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        message.kind = joney_protocol::MessageKind::Image;
        message.media = Some(joney_protocol::Media::default());
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.focus = Focus::Thread;

        match handle_key(&mut app, key(KeyCode::Char('o'))) {
            Some(Outcome::Send(Command::DownloadMedia {
                chat_jid,
                message_id,
                want,
            })) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net");
                assert_eq!(message_id, "m1");
                assert_eq!(want, joney_protocol::MediaWant::Full);
            }
            _ => panic!("o asks for the full file"),
        }
        assert!(app.status.contains("fetching"), "{}", app.status);
    }

    #[test]
    fn o_says_so_when_the_file_is_already_here_or_there_is_none() {
        let mut app = App::default();
        let mut saved = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        saved.kind = joney_protocol::MessageKind::Image;
        saved.media = Some(joney_protocol::Media {
            state: joney_protocol::MediaState::Ready,
            local_path: Some(String::from("C:/joney/media/photo.jpg")),
            ..Default::default()
        });
        let plain = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 2);
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![saved, plain],
            ..Default::default()
        });
        app.focus = Focus::Thread;

        app.cursor = Some("m1".into());
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('o'))),
            Some(Outcome::None)
        ));
        assert!(app.status.contains("already on this device"), "{}", app.status);

        app.cursor = Some("m2".into());
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('o'))),
            Some(Outcome::None)
        ));
        assert!(app.status.contains("no file"), "{}", app.status);
    }

    #[test]
    fn a_file_that_arrives_for_another_chat_is_not_attached_here() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "a@s.whatsapp.net", 1);
        message.kind = joney_protocol::MessageKind::Image;
        message.media = Some(joney_protocol::Media::default());
        app.open = Some(crate::app::OpenChat {
            jid: "a@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());

        let ready = joney_protocol::Media {
            state: joney_protocol::MediaState::Ready,
            local_path: Some(String::from("C:/joney/media/photo.jpg")),
            ..Default::default()
        };
        app.on_event(joney_protocol::Event::MediaReady {
            message_id: "m1".into(),
            chat_jid: "b@s.whatsapp.net".into(),
            media: ready.clone(),
        });
        let open = app.open.as_ref().expect("a chat is open");
        assert!(
            open.messages[0].media.as_ref().and_then(|m| m.local_path.clone()).is_none(),
            "a file fetched for another chat is not this message's"
        );

        app.on_event(joney_protocol::Event::MediaReady {
            message_id: "m1".into(),
            chat_jid: "a@s.whatsapp.net".into(),
            media: ready,
        });
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(
            open.messages[0].media.as_ref().and_then(|m| m.local_path.clone()),
            Some(String::from("C:/joney/media/photo.jpg"))
        );
    }

    #[test]
    fn copying_a_photo_copies_the_path_it_was_saved_to() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        message.kind = joney_protocol::MessageKind::Image;
        message.media = Some(joney_protocol::Media {
            local_path: Some(String::from("C:/joney/media/photo.jpg")),
            ..Default::default()
        });
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.focus = Focus::Thread;

        handle_key(&mut app, key(KeyCode::Enter));
        match handle_key(&mut app, key(KeyCode::Char('c'))) {
            Some(Outcome::Copy(text)) => assert_eq!(text, "C:/joney/media/photo.jpg"),
            _ => panic!("copy takes the path the file was saved to"),
        }
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.text == "copied the file's path"),
            "and the note says which it took: {:?}",
            app.toasts
        );
    }

    #[test]
    fn a_photo_that_was_never_downloaded_says_it_has_nothing_to_copy() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        message.kind = joney_protocol::MessageKind::Image;
        message.media = Some(joney_protocol::Media::default());
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.focus = Focus::Thread;

        // The row is not offered, so the press falls through to the box; the
        // message itself still answers honestly if it is asked.
        assert_eq!(
            app.copy_target("m1"),
            crate::actions::CopyTarget::Nothing,
            "nothing on it can be copied yet"
        );
        handle_key(&mut app, key(KeyCode::Enter));
        let menu = app.actions.as_ref().expect("the menu is up");
        assert!(
            !menu.rows().contains(&crate::actions::Action::Copy),
            "and the menu does not offer it"
        );
    }

    #[test]
    fn jumping_from_a_reply_moves_the_cursor_to_the_message_it_quotes() {
        let mut app = App::default();
        let first = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        let mut answer = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 2);
        answer.text = Some("about that".into());
        answer.reply_to = Some("m1".into());
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![first, answer],
            ..Default::default()
        });
        app.cursor = Some("m2".into());
        app.focus = Focus::Thread;

        // J is the shortcut, and the menu offers the same thing.
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('J'))),
            Some(Outcome::None)
        ));
        assert_eq!(app.cursor.as_deref(), Some("m1"), "the cursor moved to the quote");

        app.cursor = Some("m2".into());
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('j'))),
            Some(Outcome::None)
        ));
        assert_eq!(app.cursor.as_deref(), Some("m1"), "and the menu row does too");
        assert!(app.actions.is_none(), "the menu closes on the choice");
    }

    #[test]
    fn a_quote_older_than_the_window_is_said_to_be_missing() {
        let mut app = App::default();
        let mut answer = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 2);
        answer.reply_to = Some("m0".into());
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![answer],
            ..Default::default()
        });
        app.cursor = Some("m2".into());
        app.focus = Focus::Thread;

        handle_key(&mut app, key(KeyCode::Char('J')));
        assert_eq!(app.cursor.as_deref(), Some("m2"), "the cursor stays put");
        assert!(
            app.status.contains("older than this window"),
            "and the line says why: {}",
            app.status
        );
    }

    #[test]
    fn t_sets_how_long_a_chats_messages_last() {
        let mut app = App::default();
        let mut chat = joney_protocol::Chat::default();
        chat.jid = String::from("a@s.whatsapp.net");
        chat.name = String::from("Meera");
        app.chats = vec![chat];
        app.selected = 0;
        app.focus = Focus::List;

        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('t'))),
            Some(Outcome::None)
        ));
        let picker = app.disappearing.as_ref().expect("the chooser is up");
        assert_eq!(picker.chat_jid, "a@s.whatsapp.net");

        // Off is where it starts, because that is the chat's timer now; one
        // step down is a day.
        handle_key(&mut app, key(KeyCode::Down));
        // Two presses: the first asks, the second sets what it asked about.
        handle_key(&mut app, key(KeyCode::Enter));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::Disappearing { chat_jid, secs })) => {
                assert_eq!(chat_jid, "a@s.whatsapp.net");
                assert_eq!(secs, 86_400);
            }
            _ => panic!("the second press sets the timer it is on"),
        }
        assert!(app.disappearing.is_none(), "and the chooser closes");

        // Escape closes it and sends nothing.
        handle_key(&mut app, key(KeyCode::Char('t')));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Esc)),
            Some(Outcome::None)
        ));
        assert!(app.disappearing.is_none());
    }

    #[test]
    fn a_privacy_change_is_answered_by_the_account_not_by_the_key() {
        let mut app = App::default();
        handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        );
        app.settings
            .as_mut()
            .expect("the card is up")
            .set_privacy(joney_protocol::PrivacySettings {
                last_seen: String::from("contacts"),
                profile_photo: String::from("contacts"),
                about: String::from("contacts"),
                status: String::from("contacts"),
                read_receipts: String::from("all"),
                group_add: String::from("contacts"),
                writable: true,
            });
        let _ = app.drain_pending();

        // Enter on a row asks the account to change it, and the answer to that
        // change carries the rules, so the card draws the answer rather than the
        // keypress. It used to ask for the rules a second time beside the change,
        // which was a default and not a decision: the second answer arrives
        // after the first and can disagree with it, and on the sidecar it says
        // the account cannot write, which would leave a read-only card over a
        // change that had just been made.
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::PrivacySet { field, value })) => {
                assert!(!field.is_empty(), "a row was chosen");
                assert!(!value.is_empty(), "and a value to change it to");
            }
            _ => panic!("enter changes the row it is on"),
        }
        let queued = app.drain_pending();
        assert!(
            !queued
                .iter()
                .any(|command| matches!(command, Command::PrivacyGet)),
            "the change's own answer carries the rules, so nothing is read again: {queued:?}"
        );
    }

    /// The whole chain, on a sidecar session: a card that may write, enter on a
    /// rule, and the change's own answer carrying every rule. The card holds
    /// what the account took, it can change another one, and nothing is left on
    /// the status row claiming a change is in flight.
    #[test]
    fn a_change_lands_on_the_card_from_the_changes_own_answer() {
        let mut app = App::default();
        handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        );
        app.settings
            .as_mut()
            .expect("the card is up")
            .set_privacy(joney_protocol::PrivacySettings {
                last_seen: String::from("contacts"),
                profile_photo: String::from("all"),
                about: String::from("contacts"),
                status: String::from("contacts"),
                read_receipts: String::from("all"),
                group_add: String::from("contacts"),
                writable: true,
            });
        let _ = app.drain_pending();

        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::PrivacySet { field, value })) => {
                assert_eq!(field, "last_seen", "the row the card opens on");
                assert_eq!(value, "contact_blacklist", "the next rule in its list");
            }
            _ => panic!("enter changes the row it is on"),
        }
        assert_eq!(
            app.status,
            crate::app::CHANGING_PRIVACY_LINE,
            "the line says a change is being made while it waits"
        );

        // The account takes it and answers with every rule it now holds.
        app.on_reply(joney_protocol::Reply::ok(
            "1",
            serde_json::json!({
                "last_seen": "contact_blacklist",
                "profile_photo": "all",
                "about": "contacts",
                "status": "contacts",
                "read_receipts": "all",
                "group_add": "contacts",
                "writable": true
            }),
        ));

        let card = app.settings.as_ref().expect("the card stays up");
        assert_eq!(
            card.next_value(),
            Some(("last_seen", "none")),
            "the card holds what the account took, and offers the rule after it"
        );
        assert!(
            app.status.is_empty(),
            "and nothing is left claiming a change is in flight: {:?}",
            app.status
        );
    }

    /// The star answer settles the thread row too. It used to leave the icon as
    /// it was when the chat was read, so a second press asked for the same
    /// change again and a star could not be taken off from the thread.
    #[test]
    fn the_star_answer_settles_the_row_in_the_thread() {
        let mut app = a_thread_with_one_message();
        match handle_key(&mut app, key(KeyCode::Char('s'))) {
            Some(Outcome::Send(Command::Star { on: true, .. })) => {}
            _ => panic!("s stars the message under the cursor"),
        }
        assert!(
            app.open
                .as_ref()
                .expect("open")
                .messages
                .iter()
                .all(|message| !message.starred),
            "nothing is starred until the store says so"
        );

        app.on_reply(joney_protocol::Reply::ok(
            "1",
            serde_json::json!({ "message_id": "m1", "starred": true }),
        ));
        assert!(
            app.open.as_ref().expect("open").messages[0].starred,
            "the answer says the star is on"
        );

        // And the next press takes it off, because the row now knows.
        match handle_key(&mut app, key(KeyCode::Char('s'))) {
            Some(Outcome::Send(Command::Star { on: false, .. })) => {}
            _ => panic!("the second press clears the star"),
        }
    }

    /// `u` asks the store to clear a star and leaves the row alone until the
    /// store answers: a list that dropped it on the keypress would be showing a
    /// change that had not been made.
    #[test]
    fn unstarring_keeps_the_row_until_the_store_answers() {
        let mut app = App::default();
        let mut list = crate::starred::Starred::loading();
        let mut message = joney_protocol::Message::new("m1", "a@s.whatsapp.net", 1);
        message.text = Some(String::from("the invoice is late"));
        list.set_hits(vec![joney_protocol::SearchHit {
            chat_jid: String::from("a@s.whatsapp.net"),
            chat_name: String::from("Aarav"),
            message,
        }]);
        app.starred = Some(list);

        match handle_key(&mut app, key(KeyCode::Char('u'))) {
            Some(Outcome::Send(Command::Star { on: false, message_id, .. })) => {
                assert_eq!(message_id, "m1", "the row under the cursor");
            }
            _ => panic!("u clears the star on the selected row"),
        }
        let list = app.starred.as_ref().expect("the list stays up");
        assert_eq!(list.hits.len(), 1, "the row stays until the store answers");
        assert_eq!(
            list.pending.as_deref(),
            Some("m1"),
            "and the list is waiting on that message"
        );
    }

    #[test]
    fn ctrl_p_asks_who_this_account_is_as_well_as_its_privacy() {
        let mut app = App::default();
        let outcome = handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        );
        assert!(
            app.settings.is_some(),
            "the settings card opens"
        );
        assert!(
            matches!(outcome, Some(Outcome::Send(Command::PrivacyGet))),
            "and asks for the privacy rules"
        );
        let queued = app.drain_pending();
        assert!(
            queued.iter().any(|command| matches!(command, Command::ProfileGet)),
            "while the profile is asked for beside it: {queued:?}"
        );
    }

    /// A profile card with an answer in it, as if the account had replied.
    fn a_card_with_a_profile(app: &mut App) {
        handle_key(
            app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        );
        app.settings
            .as_mut()
            .expect("the card is up")
            .set_profile(joney_protocol::AccountProfile {
                jid: String::from("919800000001@s.whatsapp.net"),
                push_name: String::from("Aarav"),
                about: String::from("on the terminal"),
                devices: 2,
            });
        let _ = app.drain_pending();
    }

    #[test]
    fn a_types_the_about_text_and_enter_saves_it_to_the_account() {
        let mut app = App::default();
        a_card_with_a_profile(&mut app);

        // a puts the about text in the box, where words are typed.
        handle_key(&mut app, key(KeyCode::Char('a')));
        assert!(app.settings.is_none(), "the card steps aside for the box");
        assert!(app.about_edit, "the box is holding the about text");
        assert_eq!(app.composer, "on the terminal");
        assert!(matches!(app.focus, Focus::Composer));

        // The text is replaced, not added to: backspace over what is there.
        for _ in 0.."on the terminal".chars().count() {
            handle_key(&mut app, key(KeyCode::Backspace));
        }
        assert!(app.composer.is_empty(), "the old text is gone");
        for c in "at the desk".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        // The first enter only asks, because everybody with this number sees it.
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Some(Outcome::None)
        ));
        assert!(
            app.profile_ask.is_some(),
            "the change is waiting for a second press"
        );
        assert!(
            app.status.contains("at the desk"),
            "and the prompt carries the words that would go: {}",
            app.status
        );
        // The second enter sends exactly those words.
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::ProfileSet { field, value })) => {
                assert!(
                    matches!(field, joney_protocol::ProfileField::About),
                    "the field is the about text"
                );
                assert_eq!(value, "at the desk");
            }
            _ => panic!("the second enter saves the about text"),
        }
        assert!(!app.about_edit, "the box is a message box again");
        assert!(app.composer.is_empty(), "and it is empty");
        // The card comes back and asks the account what it says now, so the new
        // value is read rather than assumed.
        assert!(app.settings.is_some(), "the card is up again");
        assert!(
            matches!(app.focus, Focus::List),
            "and the box behind it is not where a keypress lands"
        );
        let queued = app.drain_pending();
        assert!(
            queued
                .iter()
                .any(|command| matches!(command, Command::ProfileGet)),
            "and it asks for the profile: {queued:?}"
        );
    }

    #[test]
    fn an_empty_box_says_a_label_needs_a_name() {
        let mut app = App::default();
        handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
        );
        handle_key(&mut app, key(KeyCode::Char('n')));
        assert!(app.label_name.is_some(), "the box is waiting for a name");
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Some(Outcome::None)
        ));
        assert_eq!(app.status, "a label needs a name");
        assert!(app.label_name.is_some(), "and it is still waiting for one");
    }

    #[test]
    fn renaming_or_deleting_on_the_all_chats_row_says_which_row_it_needs() {
        let mut app = App::default();
        app.labels = vec![joney_protocol::Label {
            id: String::from("7"),
            name: String::from("Clients"),
            color: None,
        }];

        // The cursor starts on "all chats", which is a filter rather than a
        // label: r and d there say what they need instead of doing nothing.
        handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
        );
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('d'))),
            Some(Outcome::None)
        ));
        assert!(
            app.status.contains("move down to a label"),
            "the status says what the key needs: {}",
            app.status
        );
        assert!(
            app.label_delete.is_none(),
            "and nothing is waiting to be deleted"
        );
        handle_key(&mut app, key(KeyCode::Char('r')));
        assert!(
            app.status.contains("move down to a label"),
            "and the same for a rename: {}",
            app.status
        );
        assert!(app.label_name.is_none(), "and no name was taken");
        assert!(
            app.label_picker.is_some(),
            "the chooser stays up for the row that is wanted"
        );
    }

    #[test]
    fn the_label_chooser_makes_renames_and_deletes_labels() {
        let mut app = App::default();
        app.labels = vec![joney_protocol::Label {
            id: String::from("7"),
            name: String::from("Clients"),
            color: None,
        }];

        // n takes a name into the box, and enter makes the label.
        handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
        );
        assert!(app.label_picker.is_some(), "the chooser is up");
        handle_key(&mut app, key(KeyCode::Char('n')));
        assert!(
            app.label_picker.is_none(),
            "the chooser steps aside for the box"
        );
        for c in "Suppliers".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::LabelCreate { name, color })) => {
                assert_eq!(name, "Suppliers");
                assert!(color.is_none(), "a new label takes the first colour");
            }
            _ => panic!("enter makes the label"),
        }
        assert!(app.label_name.is_none(), "the box is a message box again");

        // r puts the highlighted label's name in the box, and enter renames it.
        handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
        );
        handle_key(&mut app, key(KeyCode::Down));
        handle_key(&mut app, key(KeyCode::Char('r')));
        assert_eq!(app.composer, "Clients", "the name to change is in the box");
        for _ in 0.."Clients".chars().count() {
            handle_key(&mut app, key(KeyCode::Backspace));
        }
        for c in "Customers".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::LabelRename { id, name, .. })) => {
                assert_eq!(id, "7");
                assert_eq!(name, "Customers");
            }
            _ => panic!("enter renames the label"),
        }

        // d asks once and deletes on the second press, because a label that
        // goes takes its chats out of that filter with it.
        handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
        );
        handle_key(&mut app, key(KeyCode::Down));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('d'))),
            Some(Outcome::None)
        ));
        assert_eq!(
            app.label_delete.as_deref(),
            Some("7"),
            "the first press only asks"
        );
        match handle_key(&mut app, key(KeyCode::Char('d'))) {
            Some(Outcome::Send(Command::LabelDelete { id })) => assert_eq!(id, "7"),
            _ => panic!("the second press deletes"),
        }
        assert!(app.label_delete.is_none(), "and the ask is spent");

        // Escape in the box leaves a label name alone.
        handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
        );
        handle_key(&mut app, key(KeyCode::Char('n')));
        handle_key(&mut app, key(KeyCode::Char('x')));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Esc)),
            Some(Outcome::None)
        ));
        assert!(app.label_name.is_none(), "escape lets the name go");
        assert!(app.composer.is_empty(), "and takes the words with it");
    }
    #[test]
    fn n_takes_the_account_name_into_the_box_and_enter_saves_it() {
        let mut app = App::default();
        a_card_with_a_profile(&mut app);

        handle_key(&mut app, key(KeyCode::Char('n')));
        assert!(app.settings.is_none(), "the card steps aside for the box");
        assert!(app.name_edit, "the box is holding the name");
        assert_eq!(app.composer, "Aarav", "the name that is on the account");

        for _ in 0.."Aarav".chars().count() {
            handle_key(&mut app, key(KeyCode::Backspace));
        }
        for c in "Aarav S".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        // One enter asks, with the name in the prompt; the next sends it.
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Enter)),
            Some(Outcome::None)
        ));
        assert!(
            app.status.contains("Aarav S"),
            "the prompt carries the name that would go: {}",
            app.status
        );
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::ProfileSet { field, value })) => {
                assert!(
                    matches!(field, joney_protocol::ProfileField::Pushname),
                    "the field is the account's name"
                );
                assert_eq!(value, "Aarav S");
            }
            _ => panic!("the second enter saves the name"),
        }
        assert!(!app.name_edit, "the box is a message box again");
        assert!(app.composer.is_empty(), "and it is empty");
    }
    #[test]
    fn the_account_s_own_answer_is_drawn_on_the_poll_it_belongs_to() {
        let mut app = a_thread_with_one_message();
        let open = app.open.as_mut().expect("a chat is open");
        let chat = open.jid.clone();
        open.messages[0].poll = Some(joney_protocol::Poll {
            question: String::from("where do we eat"),
            options: vec![joney_protocol::PollOption {
                name: String::from("thai"),
                votes: 0,
                voters: None,
            }],
            max_answers: 1,
            my_votes: Vec::new(),
        });
        let message_id = open.messages[0].id.clone();

        app.on_event(joney_protocol::Event::PollVotesChanged {
            chat_jid: chat.clone(),
            message_id: message_id.clone(),
            my_votes: vec![String::from("thai")],
        });
        let poll = app.open.as_ref().expect("open").messages[0]
            .poll
            .as_ref()
            .expect("a poll");
        assert_eq!(
            poll.my_votes,
            vec![String::from("thai")],
            "the answer this account cast is drawn on the poll"
        );

        // A vote in another chat is not this message's.
        app.on_event(joney_protocol::Event::PollVotesChanged {
            chat_jid: String::from("b@s.whatsapp.net"),
            message_id,
            my_votes: vec![String::from("dosa")],
        });
        let poll = app.open.as_ref().expect("open").messages[0]
            .poll
            .as_ref()
            .expect("a poll");
        assert_eq!(poll.my_votes, vec![String::from("thai")], "unchanged");
    }

    #[test]
    fn a_subject_change_makes_an_open_group_card_ask_again() {
        let mut app = App::default();
        let group = String::from("120363000000000000@g.us");
        app.group = Some(crate::group::GroupCard::loading(group.clone()));

        app.on_event(joney_protocol::Event::GroupInfoChanged {
            group_jid: String::from("120363999999999999@g.us"),
            fields: vec![String::from("subject")],
        });
        assert!(
            !app.outbox
                .iter()
                .any(|command| matches!(command, Command::GroupInfo { .. })),
            "another group's change does not make this card ask"
        );

        app.on_event(joney_protocol::Event::GroupInfoChanged {
            group_jid: group,
            fields: vec![String::from("subject")],
        });
        assert!(
            app.outbox
                .iter()
                .any(|command| matches!(command, Command::GroupInfo { .. })),
            "this group's change makes the card read it again"
        );
    }

    #[test]
    fn a_membership_change_makes_an_open_group_card_ask_again() {
        let mut app = App::default();
        let group = String::from("120363000000000000@g.us");
        app.group = Some(crate::group::GroupCard::loading(group.clone()));

        // A change in a different group leaves this card alone.
        app.on_event(joney_protocol::Event::GroupParticipantsChanged {
            group_jid: String::from("120363999999999999@g.us"),
            added: Vec::new(),
            removed: vec![String::from("919800000002@s.whatsapp.net")],
            promoted: Vec::new(),
            demoted: Vec::new(),
        });
        assert!(
            !app.outbox
                .iter()
                .any(|command| matches!(command, Command::GroupInfo { .. })),
            "another group's change does not make this card ask"
        );

        app.on_event(joney_protocol::Event::GroupParticipantsChanged {
            group_jid: group,
            added: Vec::new(),
            removed: vec![String::from("919800000001@s.whatsapp.net")],
            promoted: Vec::new(),
            demoted: Vec::new(),
        });
        assert!(
            app.outbox
                .iter()
                .any(|command| matches!(command, Command::GroupInfo { .. })),
            "this group's change makes the card ask for the members again"
        );
    }

    #[test]
    fn a_chat_archived_while_it_is_open_says_where_it_went() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: String::from("919800000001@s.whatsapp.net"),
            name: String::from("Aarav"),
            ..Default::default()
        }];
        app.selected = 0;
        app.open = Some(crate::app::OpenChat {
            jid: String::from("919800000001@s.whatsapp.net"),
            name: String::from("Aarav"),
            ..Default::default()
        });
        app.focus = Focus::Thread;

        app.on_event(joney_protocol::Event::ChatUpsert {
            chat: joney_protocol::Chat {
                jid: String::from("919800000001@s.whatsapp.net"),
                name: String::from("Aarav"),
                archived: true,
                ..Default::default()
            },
        });

        assert!(app.chats.is_empty(), "the row leaves the inbox");
        assert!(
            app.open.is_some(),
            "but the thread stays: the chat still exists, and reading it is not a mistake"
        );
        assert!(
            app.status.contains("archive"),
            "and the line says where the row went: {}",
            app.status
        );
    }

    #[test]
    fn a_chat_deleted_while_it_is_open_closes_the_thread() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: String::from("919800000001@s.whatsapp.net"),
            name: String::from("Aarav"),
            ..Default::default()
        }];
        app.selected = 0;
        app.open = Some(crate::app::OpenChat {
            jid: String::from("919800000001@s.whatsapp.net"),
            name: String::from("Aarav"),
            ..Default::default()
        });
        app.focus = Focus::Thread;

        app.on_event(joney_protocol::Event::ChatRemoved {
            jid: String::from("919800000001@s.whatsapp.net"),
        });

        assert!(app.open.is_none(), "the thread of a deleted chat closes");
        assert!(app.chats.is_empty(), "and the row is gone");
        assert!(
            app.status.contains("deleted on the phone"),
            "with a word about why: {}",
            app.status
        );
    }

    #[test]
    fn a_renamed_chat_is_renamed_in_the_thread_header_too() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: String::from("919800000001@s.whatsapp.net"),
            name: String::from("+91 98000 00001"),
            ..Default::default()
        }];
        app.selected = 0;
        app.open = Some(crate::app::OpenChat {
            jid: String::from("919800000001@s.whatsapp.net"),
            name: String::from("+91 98000 00001"),
            ..Default::default()
        });

        app.on_event(joney_protocol::Event::ChatUpsert {
            chat: joney_protocol::Chat {
                jid: String::from("919800000001@s.whatsapp.net"),
                name: String::from("Aarav Singh"),
                ..Default::default()
            },
        });

        assert_eq!(app.chats[0].name, "Aarav Singh", "the row is renamed");
        assert_eq!(
            app.open.as_ref().map(|open| open.name.clone()),
            Some(String::from("Aarav Singh")),
            "and so is the header above the messages"
        );
    }

    #[test]
    fn a_poll_is_typed_in_steps_and_goes_out_on_the_last_enter() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: String::from("919800000001@s.whatsapp.net"),
            name: String::from("Aarav"),
            ..Default::default()
        }];
        app.selected = 0;

        handle_key(&mut app, key(KeyCode::Char('P')));
        assert!(app.poll_compose.is_some(), "P opens the composer");
        assert!(app.status.contains("question"), "{}", app.status);

        for c in "where do we eat".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(app.status.contains("answer 1"), "{}", app.status);

        for c in "thai".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        handle_key(&mut app, key(KeyCode::Enter));
        for c in "noodles".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(app.status.contains("answer 3"), "two answers are in: {}", app.status);

        // An empty line says there are no more answers.
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(app.status.contains("how many"), "{}", app.status);

        handle_key(&mut app, key(KeyCode::Char('1')));
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(
            app.status.contains("where do we eat"),
            "the last step shows the poll back: {}",
            app.status
        );
        assert!(app.status.contains("enter sends it"), "{}", app.status);

        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::SendPoll {
                chat_jid,
                question,
                options,
                max_answers,
                client_id,
            })) => {
                assert_eq!(chat_jid, "919800000001@s.whatsapp.net");
                assert_eq!(question, "where do we eat");
                assert_eq!(options, vec![String::from("thai"), String::from("noodles")]);
                assert_eq!(max_answers, 1);
                assert!(client_id.starts_with("local-"));
            }
            _ => panic!("the last enter sends the poll"),
        }
        assert!(app.poll_compose.is_none(), "and the composer closes");
    }

    #[test]
    fn a_group_opens_the_disappearing_chooser_on_its_own_timer() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: String::from("120363000000000000@g.us"),
            name: String::from("Family"),
            ..Default::default()
        }];
        app.selected = 0;

        // t on a group asks the group first: the chat row does not carry the
        // timer, and a group on seven days should not open on "not told".
        match handle_key(&mut app, key(KeyCode::Char('t'))) {
            Some(Outcome::Send(Command::GroupInfo { jid })) => {
                assert_eq!(jid, "120363000000000000@g.us");
            }
            _ => panic!("t asks the group for its timer"),
        }
        assert!(
            app.pending_disappearing.is_some(),
            "and waits for the answer"
        );
        assert!(app.disappearing.is_none(), "without opening on a guess");

        // The answer opens the chooser on the timer the group is actually on.
        let answer = serde_json::json!({
            "jid": "120363000000000000@g.us",
            "name": "Family",
            "topic": null,
            "participant_count": 3,
            "admin_count": 1,
            "is_locked": false,
            "is_announce": false,
            "is_join_approval_required": false,
            "member_add_mode": "all_member_add",
            "is_ephemeral": true,
            "disappearing_secs": 604800,
            "is_parent": false,
            "linked_parent_jid": null,
            "participants": []
        });
        app.on_reply(joney_protocol::Reply::ok("1", answer));
        let picker = app.disappearing.as_ref().expect("the chooser is up");
        assert_eq!(picker.now, Some(604_800), "on the timer the group is on");
        assert!(app.pending_disappearing.is_none(), "and the wait is over");
    }

    #[test]
    fn a_direct_chat_opens_the_disappearing_chooser_on_the_timer_its_row_carries() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: String::from("9199@s.whatsapp.net"),
            name: String::from("Meera"),
            ephemeral_secs: 86_400,
            ..Default::default()
        }];
        app.selected = 0;

        // A direct chat's timer is on its own row, so nothing has to be asked
        // before the chooser opens on it.
        match handle_key(&mut app, key(KeyCode::Char('t'))) {
            Some(Outcome::None) => {}
            _ => panic!("the row already carries the timer"),
        }
        let picker = app.disappearing.as_ref().expect("the chooser is up");
        assert_eq!(picker.now, Some(86_400), "on the timer the row carries");

        // A row at zero cannot say whether the timer is off or was never
        // reported here, so the chooser keeps saying it was not told rather
        // than claiming the chat is off.
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: String::from("9199@s.whatsapp.net"),
            name: String::from("Meera"),
            ..Default::default()
        }];
        app.selected = 0;
        handle_key(&mut app, key(KeyCode::Char('t')));
        let picker = app.disappearing.as_ref().expect("the chooser is up");
        assert_eq!(picker.now, None, "a zero is not a timer this device was told");
    }
    #[test]
    fn a_draft_survives_the_label_and_about_boxes_borrowing_the_composer() {
        let mut app = a_thread_with_one_message();
        // A chat in the list, that chat open, and the box ready: where a person
        // is when they type. The draft is kept on the chat's own row, so the row
        // has to be there for it to come back to.
        app.chats.push(joney_protocol::Chat {
            jid: String::from("c@s.whatsapp.net"),
            ..Default::default()
        });
        app.open_chat(String::from("c@s.whatsapp.net"), String::from("Rahul"));
        app.focus = Focus::Composer;
        for c in "half a thought".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        assert_eq!(app.composer, "half a thought", "the words are in the box");

        // The label chooser takes the box for a name, and gives it back.
        handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)),
        );
        handle_key(&mut app, key(KeyCode::Char('n')));
        assert!(app.composer.is_empty(), "the box is the label's now");
        handle_key(&mut app, key(KeyCode::Esc));
        assert_eq!(
            app.composer, "half a thought",
            "the words that were being typed came back"
        );

        // The about text borrows it the same way.
        a_card_with_a_profile(&mut app);
        handle_key(&mut app, key(KeyCode::Char('a')));
        assert_eq!(app.composer, "on the terminal", "the about text is in the box");
        handle_key(&mut app, key(KeyCode::Esc));
        assert_eq!(
            app.composer, "half a thought",
            "and the draft comes back again"
        );
    }
    #[test]
    fn an_edit_gives_the_draft_back_when_it_is_cancelled_or_sent() {
        let mut app = a_thread_with_one_message();
        app.chats.push(joney_protocol::Chat {
            jid: String::from("c@s.whatsapp.net"),
            ..Default::default()
        });
        app.open_chat(String::from("c@s.whatsapp.net"), String::from("Rahul"));
        app.focus = Focus::Composer;
        for c in "half a thought".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        assert_eq!(app.composer, "half a thought", "the words are in the box");

        // An edit takes the box, after saving the draft with its chat.
        app.save_draft();
        app.composer = String::from("the edited text");
        app.editing = Some((String::from("c@s.whatsapp.net"), String::from("m1")));

        // Escape cancels the edit and gives the draft back.
        handle_key(&mut app, key(KeyCode::Esc));
        assert!(app.editing.is_none(), "the edit is gone");
        assert_eq!(app.composer, "half a thought", "and the draft is back");

        // Sending the edit does the same.
        app.save_draft();
        app.composer = String::from("the edited text");
        app.editing = Some((String::from("c@s.whatsapp.net"), String::from("m1")));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::Edit { .. })) => {}
            _ => panic!("enter sends the edit"),
        }
        assert_eq!(
            app.composer, "half a thought",
            "the words that were being typed are back after the edit went"
        );
    }
    /// A message the bridge confirmed with no id is still on screen. The menu
    /// leaves out every row that would have to name it on the wire, and these
    /// thread keys are the other way in, so they say why instead of sending an
    /// empty id that could never land.
    #[test]
    fn a_thread_key_on_a_message_with_no_id_says_why() {
        let mut app = App::default();
        app.open_chat(String::from("c@s.whatsapp.net"), String::from("Rahul"));
        app.focus = Focus::Thread;
        let mut message = joney_protocol::Message::new(
            "",
            "c@s.whatsapp.net",
            1_700_000_000_000,
        );
        message.from_me = true;
        message.text = Some(String::from("went out unnamed"));
        app.open
            .as_mut()
            .expect("open")
            .messages
            .push(message);
        app.cursor = Some(String::new());

        for key_char in ['s', 'p', 'o', 'R', 'J'] {
            app.status.clear();
            match handle_key(&mut app, key(KeyCode::Char(key_char))) {
                Some(Outcome::Send(command)) => {
                    panic!("{key_char} sent a command about a message with no id: {command:?}")
                }
                Some(Outcome::Copy(_)) => panic!("{key_char} copied something"),
                _ => {}
            }
            assert!(
                app.status.contains("no id"),
                "{key_char} should say why it cannot act: {:?}",
                app.status
            );
        }
    }

    /// ctrl-j breaks the line where the caret is, not at the end, and the next
    /// character goes after the break: a newline that left the caret where it was
    /// would type the rest of the message in the wrong place.
    #[test]
    fn ctrl_j_breaks_the_line_where_the_caret_is() {
        let mut app = App::default();
        app.open_chat(String::from("c@s.whatsapp.net"), String::from("Rahul"));
        app.focus = Focus::Composer;
        for c in "ab".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        handle_key(&mut app, key(KeyCode::Left));
        handle_key(
            &mut app,
            TermEvent::Key(KeyEvent::new(
                KeyCode::Char('j'),
                KeyModifiers::CONTROL,
            )),
        );
        assert_eq!(app.composer, "a\nb", "the break goes where the caret was");
        handle_key(&mut app, key(KeyCode::Char('x')));
        assert_eq!(
            app.composer, "a\nxb",
            "the next character goes after the break, not before it"
        );
    }

    /// The reaction picker draws a number under each quick emoji and says "1-6
    /// quick · enter sends · esc closes". This presses those keys and checks what
    /// leaves: the number picks that emoji, the last row takes a reaction back
    /// rather than putting one on, and escape sends nothing.
    #[test]
    fn the_react_picker_does_what_its_hint_says() {
        let mut app = App::default();
        app.open_chat(String::from("c@s.whatsapp.net"), String::from("Rahul"));
        app.react = Some(crate::react::ReactPicker::new(String::from("m1")));
        let third = crate::react::ReactPicker::rows()[2].to_string();
        match handle_key(&mut app, key(KeyCode::Char('3'))) {
            Some(Outcome::Send(Command::React {
                emoji, message_id, ..
            })) => {
                assert_eq!(emoji, third, "3 is the third emoji");
                assert_eq!(message_id, "m1");
            }
            _ => panic!("3 should react with the third emoji"),
        }
        assert!(app.react.is_none(), "picking closes the picker");

        // Six to the right is the last row, which takes a reaction back.
        app.react = Some(crate::react::ReactPicker::new(String::from("m1")));
        for _ in 0..6 {
            handle_key(&mut app, key(KeyCode::Right));
        }
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::Unreact { message_id, .. })) => {
                assert_eq!(message_id, "m1")
            }
            _ => panic!("enter on the last row takes the reaction back"),
        }

        // Escape closes it and sends nothing.
        app.react = Some(crate::react::ReactPicker::new(String::from("m1")));
        match handle_key(&mut app, key(KeyCode::Esc)) {
            Some(Outcome::None) | None => {}
            _ => panic!("escape sends nothing"),
        }
        assert!(app.react.is_none(), "escape closes the picker");
    }

    /// The poll picker says "space picks · enter votes · esc cancels", and a poll
    /// that takes one answer refuses a second pick instead of quietly sending two.
    #[test]
    fn the_poll_picker_picks_one_and_says_why_it_cannot_pick_two() {
        let poll = joney_protocol::Poll {
            question: String::from("where"),
            options: vec![
                joney_protocol::PollOption {
                    name: String::from("canteen"),
                    votes: 0,
                    voters: None,
                },
                joney_protocol::PollOption {
                    name: String::from("terrace"),
                    votes: 0,
                    voters: None,
                },
            ],
            max_answers: 1,
            my_votes: vec![],
        };

        let mut app = App::default();
        app.open_chat(String::from("c@s.whatsapp.net"), String::from("Rahul"));
        app.poll = Some(crate::poll::PollPicker::new(String::from("m1"), &poll));
        handle_key(&mut app, key(KeyCode::Down));
        handle_key(&mut app, key(KeyCode::Char(' ')));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::PollVote {
                options, message_id, ..
            })) => {
                assert_eq!(options, vec![String::from("terrace")], "the row that was picked");
                assert_eq!(message_id, "m1");
            }
            _ => panic!("enter votes with what was picked"),
        }

        // A poll that takes one answer replaces what was picked rather than
        // sending two: picking a second row leaves only the second.
        app.poll = Some(crate::poll::PollPicker::new(String::from("m1"), &poll));
        handle_key(&mut app, key(KeyCode::Char(' ')));
        handle_key(&mut app, key(KeyCode::Down));
        handle_key(&mut app, key(KeyCode::Char(' ')));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::PollVote { options, .. })) => {
                assert_eq!(options, vec![String::from("terrace")], "one answer, the later pick")
            }
            _ => panic!("enter votes"),
        }

        // A poll that takes two refuses a third pick, and the line says why
        // rather than dropping it without a word.
        let two = joney_protocol::Poll {
            question: String::from("which"),
            options: vec![
                joney_protocol::PollOption {
                    name: String::from("one"),
                    votes: 0,
                    voters: None,
                },
                joney_protocol::PollOption {
                    name: String::from("two"),
                    votes: 0,
                    voters: None,
                },
                joney_protocol::PollOption {
                    name: String::from("three"),
                    votes: 0,
                    voters: None,
                },
            ],
            max_answers: 2,
            my_votes: vec![],
        };
        app.poll = Some(crate::poll::PollPicker::new(String::from("m1"), &two));
        handle_key(&mut app, key(KeyCode::Char(' ')));
        handle_key(&mut app, key(KeyCode::Down));
        handle_key(&mut app, key(KeyCode::Char(' ')));
        handle_key(&mut app, key(KeyCode::Down));
        handle_key(&mut app, key(KeyCode::Char(' ')));
        assert!(
            app.status.contains("takes 2 answer"),
            "the status says why the third pick did nothing: {:?}",
            app.status
        );
    }

    /// A search hit names a chat of its own, and a message id means nothing
    /// outside the conversation it arrived in. Opening a hit must open the hit's
    /// chat, not the one that happens to be on screen, and the message it named
    /// goes along to be landed on.
    #[test]
    fn a_search_hit_in_another_chat_opens_that_chat() {
        let mut app = App::default();
        app.chats = vec![
            joney_protocol::Chat {
                jid: String::from("a@s.whatsapp.net"),
                name: String::from("A"),
                ..Default::default()
            },
            joney_protocol::Chat {
                jid: String::from("b@s.whatsapp.net"),
                name: String::from("B"),
                ..Default::default()
            },
        ];
        app.open_chat(String::from("a@s.whatsapp.net"), String::from("A"));
        app.drain_pending();

        let mut search = crate::search::Search::new(None);
        for c in "hi".chars() {
            search.push(c);
        }
        let mut found = joney_protocol::Message::new("m5", "b@s.whatsapp.net", 5);
        found.text = Some(String::from("hi there"));
        search.set_hits(
            vec![joney_protocol::SearchHit {
                chat_jid: String::from("b@s.whatsapp.net"),
                chat_name: String::from("B"),
                message: found,
            }],
            Some(2),
        );
        app.search = Some(search);

        let outcome = handle_key(&mut app, key(KeyCode::Enter));
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(
            open.jid, "b@s.whatsapp.net",
            "the hit's chat is the one that opens"
        );
        assert!(
            app.pending_jump.is_some(),
            "and the message it named is waiting to be landed on"
        );
        match outcome {
            Some(Outcome::Send(Command::LoadMessages { chat_jid, .. })) => {
                assert_eq!(chat_jid, "b@s.whatsapp.net", "the page asked for is that chat's")
            }
            _ => panic!("opening a chat asks for its messages"),
        }
    }

    /// Enter in a status broadcast must not send. A linked device cannot post
    /// there, so a send would be a write that goes nowhere, and the words stay in
    /// the box rather than looking sent.
    #[test]
    fn enter_in_a_status_broadcast_sends_nothing() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: String::from("status@broadcast"),
            name: String::from("Status"),
            ..Default::default()
        });
        app.focus = crate::app::Focus::Composer;
        app.composer = String::from("hello");
        app.composer_caret = 5;
        let outcome = handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(outcome, Some(Outcome::None)), "nothing is sent");
        assert!(
            app.status.contains("status broadcast"),
            "and the line says why: {}",
            app.status
        );
        assert_eq!(app.composer, "hello", "the words stay in the box");
    }

    #[test]
    fn a_status_over_the_limit_says_so_instead_of_posting() {
        let mut app = App::default();
        app.status_composer = Some(crate::status::StatusComposer::new());
        app.status_composer.as_mut().expect("open").text = "a".repeat(700);
        assert!(
            matches!(
                handle_key(&mut app, key(KeyCode::Enter)),
                Some(Outcome::Send(Command::SendStatus { .. }))
            ),
            "exactly the limit posts"
        );

        // One character over is not a status, and the card says why with the
        // number rather than letting the post fail on the other end.
        app.status_composer = Some(crate::status::StatusComposer::new());
        app.status_composer.as_mut().expect("open").text = "a".repeat(701);
        let outcome = handle_key(&mut app, key(KeyCode::Enter));
        assert!(
            matches!(outcome, Some(Outcome::None)),
            "nothing is posted"
        );
        let composer = app.status_composer.as_ref().expect("the card stays");
        assert_eq!(
            composer.text.chars().count(),
            701,
            "with the words still in it"
        );
        let error = composer.error.as_deref().unwrap_or_default();
        assert!(error.contains("700"), "and the line names the limit: {error}");

        // A photo's words are a caption, and WhatsApp takes more of those: 900
        // characters is too long for a text status and fine for a photo's.
        let mut app = App::default();
        let mut composer = crate::status::StatusComposer::new();
        composer.text = "a".repeat(900);
        composer.attach(std::path::PathBuf::from("a.png"));
        app.status_composer = Some(composer);
        assert!(
            matches!(
                handle_key(&mut app, key(KeyCode::Enter)),
                Some(Outcome::Send(Command::SendStatus { .. }))
            ),
            "900 characters is a photo's caption"
        );
    }

    #[test]
    fn a_group_name_or_topic_over_the_limit_is_refused_before_it_goes() {
        let mut app = App::default();
        let mut card = crate::group::GroupCard::loading("1@g.us".into());
        card.naming = Some("n".repeat(crate::group::MAX_GROUP_NAME_CHARS + 1));
        app.group = Some(card);
        let outcome = handle_key(&mut app, key(KeyCode::Enter));
        assert!(
            matches!(outcome, Some(Outcome::None)),
            "a name over the limit goes nowhere"
        );
        assert!(
            app.group.as_ref().expect("the card stays").naming.is_some(),
            "and the name is still being typed"
        );
        assert!(
            app.status.contains("100"),
            "the line names the limit: {}",
            app.status
        );

        // The limit itself is a name.
        app.group.as_mut().expect("card").naming =
            Some("n".repeat(crate::group::MAX_GROUP_NAME_CHARS));
        let outcome = handle_key(&mut app, key(KeyCode::Enter));
        assert!(
            matches!(outcome, Some(Outcome::Send(Command::GroupSet { .. }))),
            "the limit itself goes"
        );

        // The description is the longer field, and it is refused the same way.
        let mut card = crate::group::GroupCard::loading("1@g.us".into());
        card.topic_edit = Some("t".repeat(crate::group::MAX_GROUP_TOPIC_CHARS + 1));
        app.group = Some(card);
        let outcome = handle_key(&mut app, key(KeyCode::Enter));
        assert!(
            matches!(outcome, Some(Outcome::None)),
            "a topic over the limit goes nowhere"
        );
        assert!(
            app.group
                .as_ref()
                .expect("the card stays")
                .topic_edit
                .is_some(),
            "and the topic is still being typed"
        );
        assert!(
            app.status.contains("512"),
            "the line names the limit: {}",
            app.status
        );
    }

    #[test]
    fn a_paste_lands_in_the_box_where_the_caret_is() {
        let mut app = App::default();
        app.focus = Focus::Composer;
        app.composer = "look: ".into();
        app.composer_caret = 6;
        handle_key(&mut app, TermEvent::Paste("https://example.com/a-link".into()));
        assert_eq!(app.composer, "look: https://example.com/a-link");
        assert_eq!(
            app.composer_caret,
            "look: https://example.com/a-link".chars().count(),
            "the caret is after what was pasted"
        );

        // A paste with newlines in it keeps them: a pasted paragraph is a
        // message with paragraphs in it.
        handle_key(&mut app, TermEvent::Paste("\r\nsecond line".into()));
        assert_eq!(app.composer, "look: https://example.com/a-link\nsecond line");

        // A paste that would take the message past the limit is refused whole.
        let mut app = App::default();
        app.focus = Focus::Composer;
        app.composer = "kept".into();
        app.composer_caret = 4;
        handle_key(&mut app, TermEvent::Paste("x".repeat(app::MAX_MESSAGE_CHARS)));
        assert_eq!(app.composer, "kept", "nothing of it was taken");
        assert!(
            app.status.contains("at most 65536"),
            "and the line says why: {}",
            app.status
        );

        // Nothing else takes a paste: not the list, and not the box under an
        // overlay that owns the keyboard.
        let mut app = App::default();
        app.focus = Focus::List;
        handle_key(&mut app, TermEvent::Paste("ignored".into()));
        assert!(app.composer.is_empty(), "the list does not take text");
        let mut app = App::default();
        app.focus = Focus::Composer;
        app.open_overlay(crate::overlay::Overlay::help());
        handle_key(&mut app, TermEvent::Paste("ignored".into()));
        assert!(app.composer.is_empty(), "an overlay owns the keyboard");
    }

    /// The second press asks the account for the timer and says it is being set.
    /// The line that says the timer is set comes from the answer, not from here.
    #[test]
    fn setting_a_timer_waits_for_the_account() {
        let mut app = App::default();
        let mut picker = crate::disappearing::DisappearingPicker::new(
            "c@s.whatsapp.net".into(),
            "Aarav".into(),
            None,
        );
        picker.next();
        app.disappearing = Some(picker);
        handle_key(&mut app, key(KeyCode::Enter));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::Disappearing { secs, .. })) => assert_eq!(secs, 86_400),
            _ => panic!("the second press asks for the timer"),
        }
        assert!(
            app.status.contains("setting disappearing messages to 24 hours"),
            "the line says it is being set, not that it is set: {:?}",
            app.status
        );
        assert!(
            app.pending_timer.is_some(),
            "and the screen knows what it is waiting on"
        );
    }

    #[test]
    fn the_disappearing_chooser_asks_before_it_sets_a_timer() {
        let mut app = App::default();
        let mut picker = crate::disappearing::DisappearingPicker::new(
            "c@s.whatsapp.net".into(),
            "Aarav".into(),
            None,
        );
        picker.next();
        app.disappearing = Some(picker);

        // The first press only asks, and the chooser stays up.
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::None) => {}
            _ => panic!("the first press only asks"),
        }
        assert!(app.disappearing.is_some(), "the chooser stays up");
        assert!(
            app.disappearing.as_ref().expect("up").asking,
            "and it is asking"
        );

        // Moving the cursor drops the question: an answer nobody meant must not
        // fire on the next row.
        handle_key(&mut app, key(KeyCode::Down));
        assert!(!app.disappearing.as_ref().expect("up").asking);

        // Back to 24 hours, then two presses on that row: the first asks, the
        // second sets it.
        handle_key(&mut app, key(KeyCode::Up));
        handle_key(&mut app, key(KeyCode::Enter));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::Disappearing { secs, .. })) => {
                assert_eq!(secs, 86_400, "24 hours, the row the cursor is on")
            }
            _ => panic!("the second press sets the timer"),
        }
        assert!(app.disappearing.is_none(), "and the chooser closes");
    }

    /// PageUp at the top of a thread where the store has nothing older says so
    /// and asks for nothing: a key that sends a request the daemon can only
    /// answer with an empty page is a round trip spent on nothing.
    #[test]
    fn pgup_at_the_start_of_a_thread_asks_for_nothing_and_says_why() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: String::from("a@s.whatsapp.net"),
            name: String::from("Meera"),
            messages: vec![joney_protocol::Message::new("m1", "a@s.whatsapp.net", 10)],
            ..Default::default()
        });
        app.focus = Focus::Thread;
        match handle_key(&mut app, key(KeyCode::PageUp)) {
            Some(Outcome::None) => {}
            _ => panic!("pgup at the start asks for nothing"),
        }
        assert_eq!(app.status, "nothing older on this device");
    }

    #[test]
    fn pgdn_turns_a_page_of_the_key_list() {
        let mut app = App::default();
        app.open_overlay(crate::overlay::Overlay::help());
        handle_key(&mut app, key(KeyCode::PageDown));
        assert_eq!(app.overlay.as_ref().and_then(|o| o.page()), Some(1));
        handle_key(&mut app, key(KeyCode::PageUp));
        assert_eq!(app.overlay.as_ref().and_then(|o| o.page()), Some(0));
        // Space turns it forward as well: a page of keys reads like a page.
        handle_key(&mut app, key(KeyCode::Char(' ')));
        assert_eq!(app.overlay.as_ref().and_then(|o| o.page()), Some(1));
    }

    #[test]
    fn x_on_the_diagnostics_card_asks_before_it_clears_the_cache() {
        let mut app = App::default();
        app.diagnostics = Some(crate::diagnostics::Diagnostics::loading());

        // The first press only asks, and it opens on no: this deletes files.
        match handle_key(&mut app, key(KeyCode::Char('x'))) {
            Some(Outcome::None) => {}
            _ => panic!("x asks first"),
        }
        let overlay = app.overlay.take().expect("a question is up");
        assert_eq!(overlay.title(), "clear the media cache");
        assert_eq!(overlay.selected(), Some(false), "and it opens on no");

        // Closing it without answering deletes nothing.
        match app.close_overlay() {
            Outcome::None => {}
            _ => panic!("closing the question clears nothing"),
        }

        // The second press is the one that does it.
        app.open_overlay(crate::overlay::Overlay::confirm_clear_cache());
        app.overlay_choose(true);
        match app.accept_overlay() {
            Outcome::Send(Command::ClearCache) => {}
            _ => panic!("the second press clears the cache"),
        }
        assert!(
            app.status.contains("clearing the media cache"),
            "and says it is clearing: {}",
            app.status
        );
    }

    #[test]
    fn a_cache_clear_answer_says_what_it_freed_and_asks_for_the_storage_again() {
        let mut app = App::default();
        app.diagnostics = Some(crate::diagnostics::Diagnostics::loading());
        app.on_reply(joney_protocol::Reply::ok(
            "1",
            joney_protocol::CacheCleared {
                files: 2,
                bytes: 3 * 1024,
            },
        ));
        assert!(
            app.status.contains("cleared 2 files") && app.status.contains("3.0 KB"),
            "the sentence says what went and what it freed: {}",
            app.status
        );
        assert!(
            app.drain_pending()
                .iter()
                .any(|c| matches!(c, Command::StorageInfo)),
            "the storage line is asked again so it draws what is on disk now"
        );

        // Nothing to clear is not an error, and it says so rather than "0 files".
        app.on_reply(joney_protocol::Reply::ok(
            "2",
            joney_protocol::CacheCleared { files: 0, bytes: 0 },
        ));
        assert_eq!(app.status, "there was nothing in the media cache");
    }

    #[test]
    fn y_in_the_thread_sends_a_failed_message_again() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        let mut failed = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        failed.from_me = true;
        failed.ack = joney_protocol::Ack::Failed;
        failed.text = Some(String::from("the words that did not go"));
        app.open.as_mut().expect("open").messages.push(failed);
        app.cursor = Some(String::from("m1"));
        app.focus = Focus::Thread;

        match handle_key(&mut app, key(KeyCode::Char('y'))) {
            Some(Outcome::Send(Command::SendText { text, .. })) => {
                assert_eq!(text, "the words that did not go")
            }
            _ => panic!("y sends the failed message's words again"),
        }

        // On a message that went, it says why it did nothing.
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        let mut sent = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 10);
        sent.from_me = true;
        sent.ack = joney_protocol::Ack::Sent;
        sent.text = Some(String::from("this one went"));
        app.open.as_mut().expect("open").messages.push(sent);
        app.cursor = Some(String::from("m2"));
        app.focus = Focus::Thread;
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('y'))),
            Some(Outcome::None)
        ));
        assert!(app.status.contains("failed"), "{}", app.status);
    }

    #[test]
    fn escape_leaves_the_about_text_alone() {
        let mut app = App::default();
        a_card_with_a_profile(&mut app);
        handle_key(&mut app, key(KeyCode::Char('a')));
        for c in " half typed".chars() {
            handle_key(&mut app, key(KeyCode::Char(c)));
        }
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Esc)),
            Some(Outcome::None)
        ));
        assert!(!app.about_edit, "escape lets the about text go");
        assert!(app.composer.is_empty(), "and takes the words with it");
    }

    #[test]
    fn a_picker_from_the_last_chat_closes_when_another_chat_opens() {
        let mut app = a_thread_with_one_message();
        handle_key(&mut app, key(KeyCode::Enter));
        handle_key(&mut app, key(KeyCode::Char('+')));
        assert!(app.react.is_some(), "the picker is up");

        // Another chat opens while it is. The picker is about a message in the
        // chat being left, and it would send with whichever chat is open when
        // the emoji is chosen.
        app.open_chat("b@s.whatsapp.net".into(), "Rahul".into());
        assert!(
            app.react.is_none(),
            "the picker goes with the chat it belonged to"
        );
        assert!(app.actions.is_none(), "and so does the menu");
    }

    #[test]
    fn reacting_picks_one_emoji_and_sends_it() {
        let mut app = a_thread_with_one_message();
        handle_key(&mut app, key(KeyCode::Enter));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('+'))),
            Some(Outcome::None)
        ));
        assert!(app.react.is_some(), "the picker is up");
        assert!(app.actions.is_none(), "and the menu handed over");

        // 3 is the third emoji, picked without moving the cursor first.
        match handle_key(&mut app, key(KeyCode::Char('3'))) {
            Some(Outcome::Send(Command::React {
                chat_jid,
                message_id,
                emoji,
            })) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net");
                assert_eq!(message_id, "m1");
                assert_eq!(emoji, "😂");
            }
            _ => panic!("a number picks that emoji"),
        }
        assert!(app.react.is_none(), "the picker closes on the choice");
    }

    #[test]
    fn the_last_row_of_the_picker_takes_the_reaction_off() {
        let mut app = a_thread_with_one_message();
        handle_key(&mut app, key(KeyCode::Enter));
        handle_key(&mut app, key(KeyCode::Char('+')));
        for _ in 0..10 {
            handle_key(&mut app, key(KeyCode::Right));
        }
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::Unreact {
                chat_jid,
                message_id,
            })) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net");
                assert_eq!(message_id, "m1");
            }
            _ => panic!("the last row takes the reaction off"),
        }
        assert!(app.react.is_none(), "the picker closes on the choice");
    }

    #[test]
    fn f_opens_the_forward_chooser_and_enter_sends_the_message_on() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        message.text = Some("the thing I said".into());
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.chats = vec![
            joney_protocol::Chat {
                jid: "a@s.whatsapp.net".into(),
                name: "Ravi".into(),
                ..Default::default()
            },
            joney_protocol::Chat {
                jid: "b@s.whatsapp.net".into(),
                name: "Sana".into(),
                ..Default::default()
            },
        ];
        app.cursor = Some("m1".into());
        app.focus = Focus::Thread;

        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('f'))),
            Some(Outcome::None)
        ));
        assert!(app.forward.is_some(), "f opens the chooser");
        assert_eq!(
            app.forward.as_ref().map(|picker| picker.chats.len()),
            Some(2),
            "every chat the list knows is offered"
        );

        // Down to the second chat, then enter, as a person would.
        handle_key(&mut app, key(KeyCode::Down));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::Forward {
                chat_jid,
                message_id,
                to_jid,
            })) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net", "the message's own chat");
                assert_eq!(message_id, "m1", "the message under the cursor");
                assert_eq!(to_jid, vec!["b@s.whatsapp.net".to_string()]);
            }
            _ => panic!("expected a forward"),
        }
        assert!(app.forward.is_none(), "the chooser closes on the choice");
    }

    #[test]
    fn escape_closes_the_forward_chooser_without_sending() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        });
        app.forward = Some(crate::forward::ForwardPicker::new(
            vec![joney_protocol::Chat {
                jid: "a@s.whatsapp.net".into(),
                name: "Ravi".into(),
                ..Default::default()
            }],
            "m1".into(),
            "hello".into(),
        ));
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Esc)),
            Some(Outcome::None)
        ));
        assert!(app.forward.is_none());
    }

    #[test]
    fn a_photo_picked_on_the_group_card_is_sent_as_a_group_set() {
        let dir = std::env::temp_dir().join(format!("joney-photo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("photo.jpg");
        std::fs::write(&file, b"not really a jpeg").expect("the file");

        let mut app = App::default();
        app.group = Some(crate::group::GroupCard::loading("1@g.us".into()));

        // P asks for a photo, and the picker that opens is for a photo.
        assert!(matches!(
            handle_key(&mut app, key(KeyCode::Char('P'))),
            Some(Outcome::None)
        ));
        assert_eq!(app.picker_for, PickerFor::Photo);
        assert!(app.picker.is_some(), "P opens the picker");

        // Stand the picker in the temp dir, where the one file is under the
        // cursor, and press enter as a person would.
        app.picker = Some(crate::picker::Picker::open(&dir));
        match handle_key(&mut app, key(KeyCode::Enter)) {
            Some(Outcome::Send(Command::GroupSet { jid, field, value })) => {
                assert_eq!(jid, "1@g.us");
                assert_eq!(field, joney_protocol::GroupField::Photo);
                assert_eq!(value, file.to_string_lossy(), "the path that was picked");
            }
            _ => panic!("the picked file did not become a group_set"),
        }
        assert!(app.pending_photo, "the card knows an answer is coming");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
