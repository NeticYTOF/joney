//! joney's terminal interface.
//!
//! The UI draws, takes keys, and sends commands to the daemon over a local
//! socket. It has no network code and no database, and it reads only pictures.
//! That is the whole memory story: the process with the budget is the one with
//! nothing heavy linked into it.

pub mod app;
pub mod backdrop;
pub mod demo;
pub mod icons;
pub mod ipc;
pub mod looks;
pub mod motion;
mod pace;
pub mod paint;
pub mod pictures;
pub mod popup;
pub mod scenery;
pub mod sheet;
pub mod text;
pub mod theme;
pub mod ui;

use std::io::{BufWriter, Stdout, Write, stdout};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine;
use crossterm::event::{
    self,
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste, EnableFocusChange,
    EnableMouseCapture, Event as TermEvent,
};
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;

use crate::app::{App, Tone};
use crate::ipc::{Conn, Incoming};
use crate::pace::Pace;

type Terminal = ratatui::Terminal<CrosstermBackend<BufWriter<Stdout>>>;

/// Run the UI on a connection that is already open. `settings` is where the
/// theme is remembered; without it nothing is.
///
/// The binary probes the daemon and then hands the *same* connection over. A
/// probe that closed and reopened would race a named-pipe server that keeps one
/// instance ready, and "all pipe instances are busy" is a confusing way to
/// greet someone.
pub async fn run_with(conn: Conn, settings: Option<PathBuf>) -> anyhow::Result<()> {
    let mut app = App::default();
    app.motion.set(true);
    if let Some(saved) = settings.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
        app.apply_settings(&saved);
    }
    app.out = App::startup_commands();
    let _screen = Screen::open()?;
    // every start is a new arrangement of whatever the theme has in it
    let lot = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), 0u8);
    app.scene_from = (lot % 3000) as f32;
    app.world.replace(scenery::World::begin((lot >> 32) as usize % 1000));
    // small blocks are what a real terminal has, and one in a web page has not
    app.theme.coarse = !backdrop::fine_here();
    app.sheet.replace(app.theme.coarse.then(sheet::Sheet::default));
    app.theme.fill = backdrop::deaf_here();
    // a whole frame goes to the terminal at once, and not a line at a time
    let mut terminal = ratatui::Terminal::new(CrosstermBackend::new(BufWriter::with_capacity(1 << 17, stdout())))?;
    terminal.clear()?;
    let result = live(&mut terminal, &mut app, conn, settings.as_deref()).await;
    app.keep_draft();
    result
}

/// The loop. It is janem's: everything that has come in is dealt with, a frame is drawn
/// if one is due, and then it waits for a key or for the next frame.
async fn live(terminal: &mut Terminal, app: &mut App, conn: Conn, settings: Option<&Path>) -> anyhow::Result<()> {
    let mut client = conn.into_client();
    let mut linked = true;
    let mut worn = String::new();
    let mut pace = Pace::new();
    let mut dissolve = theme::Dissolve::default();
    // with nothing moving a frame is only drawn when there is something new to show
    let (mut look, mut seen) = (true, Instant::now());
    loop {
        while linked {
            match client.waiting() {
                Ok(Some(incoming)) => take(app, incoming),
                Ok(None) => break,
                Err(_) => {
                    linked = false;
                    app.link = joney_protocol::BridgeConnState::Offline;
                    app.say("joney's helper has stopped. Close joney and open it again.", Tone::Bad);
                }
            }
            look = true;
        }
        app.pictures.borrow_mut().collect();
        app.tick();
        for command in std::mem::take(&mut app.out) {
            // A command that cannot be written has not been sent. The result was thrown away, so
            // a broken write side left the window looking alive while every keypress went nowhere:
            // the row was drawn, no tick ever came, and nothing said why. The read side stays open
            // in that state, so `waiting` never reports the connection gone either.
            if client.send(command).await.is_none() && linked {
                linked = false;
                app.link = joney_protocol::BridgeConnState::Offline;
                app.say("joney's helper has stopped. Close joney and open it again.", Tone::Bad);
            }
        }
        outside(app, settings);
        if app.quit {
            // whatever was half written is kept, and that has to be sent too
            app.keep_draft();
            for command in std::mem::take(&mut app.out) {
                client.send(command).await;
            }
            client.finish().await;
            return Ok(());
        }

        let moving = dissolve.moving() || looking(app) || app.motion.wait() < Pace::SLOW;
        // more than one key can be waiting, and then they are all dealt with before the next
        // frame rather than each being given a frame of its own to wait for
        let hurried = pace.early() && event::poll(Duration::ZERO)?;
        if !hurried && (look || moving || rest(app).is_some_and(|rest| seen.elapsed() >= rest)) {
            (look, seen) = (false, Instant::now());
            pace.start();
            // a frame is shown whole or not at all, in a terminal that knows how
            crossterm::queue!(stdout(), BeginSynchronizedUpdate)?;
            // one look turns into the next, words, paper and all
            dissolve.during(app, |app| -> anyhow::Result<()> {
                let paper = backdrop::wear(&app.theme);
                if paper != worn {
                    backdrop::send(&paper);
                    worn = paper;
                }
                terminal.draw(|frame| {
                    ui::draw(frame, app);
                    // the frame itself is still to be written, so this goes before it
                    if app.full.take()
                        && let Some(sheet) = app.sheet.borrow().as_ref()
                    {
                        backdrop::send(&sheet.fresh(app.theme.paper()));
                    }
                })?;
                Ok(())
            })?;
            crossterm::execute!(stdout(), EndSynchronizedUpdate)?;
            pace.finish();
        }

        let moving = dissolve.moving() || looking(app) || app.motion.wait() < Pace::SLOW;
        if !hurried && !(if moving { pace.key_or_frame()? } else { event::poll(app.motion.wait())? }) {
            continue;
        }
        look = true;
        handle(app, event::read()?);
    }
}

/// Whether the scene moves: always, while somebody is looking.
fn looking(app: &App) -> bool {
    app.focused && app.motion.on()
}

fn take(app: &mut App, incoming: Incoming) {
    match incoming {
        Incoming::Reply(reply) => app.on_reply(reply),
        Incoming::Push(push) => {
            if matches!(push.event, joney_protocol::Event::MessageNew { .. }) {
                app.motion.fire("stir", 2600.0);
            }
            app.on_event(push.event);
        }
    }
}

fn handle(app: &mut App, event: TermEvent) {
    match event {
        TermEvent::Key(key) => app.key(key),
        TermEvent::Mouse(mouse) => app.mouse(mouse),
        TermEvent::Paste(text) => app.paste(&text),
        TermEvent::FocusGained => app.focus_changed(true),
        TermEvent::FocusLost => app.focus_changed(false),
        TermEvent::Resize(..) => {}
    }
}

/// How long until another frame is wanted when nothing is moving. `None` is until
/// something happens, which is what makes a joney nobody is looking at cost nothing.
fn rest(app: &App) -> Option<Duration> {
    if app.pictures.borrow().waiting() {
        return Some(Duration::from_millis(50));
    }
    if app.linking.as_ref().is_some_and(|l| l.until.is_some()) || !app.typing.is_empty() || app.toast.is_some() {
        return Some(Duration::from_secs(1));
    }
    None
}

/// The things the app asks of the world outside it.
fn outside(app: &mut App, settings: Option<&Path>) {
    if let Some(text) = app.clip.take() {
        // the terminal keeps the clipboard, so this works over ssh as well
        let coded = base64::engine::general_purpose::STANDARD.encode(text);
        let _ = write!(stdout(), "\x1b]52;c;{coded}\x07");
    }
    if let Some(path) = app.reveal.take()
        && let Err(e) = reveal(Path::new(&path))
    {
        app.say(&format!("That file wouldn't open ({e})."), Tone::Bad);
    }
    if std::mem::take(&mut app.unsaved)
        && let Some(path) = settings
        && let Err(e) = std::fs::write(path, app.settings())
    {
        app.say(&format!("Your theme couldn't be saved ({e})."), Tone::Bad);
    }
}

/// Open a file somebody sent, if it is a kind that can only be looked at.
/// Anything that might run is shown in its folder instead.
fn reveal(path: &Path) -> std::io::Result<()> {
    if !path.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "it isn't there any more"));
    }
    let safe = opens_safely(path);
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("explorer.exe");
        let path = path.canonicalize()?.display().to_string().trim_start_matches(r"\\?\").to_owned();
        // explorer wants its own quoting, and a file name on windows cannot hold a quote
        c.raw_arg(if safe { format!("\"{path}\"") } else { format!("/select,\"{path}\"") });
        c
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut c = std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
        c.arg(if safe { path.canonicalize()? } else { path.canonicalize()?.parent().unwrap_or(path).to_path_buf() });
        c
    };
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    command.spawn().map(|_| ())
}

fn opens_safely(path: &Path) -> bool {
    const SAFE: [&str; 17] = [
        "jpg", "jpeg", "png", "webp", "gif", "bmp", "mp4", "mov", "mkv", "webm", "mp3", "ogg", "opus", "m4a", "wav", "pdf",
        "txt",
    ];
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| SAFE.contains(&e.to_ascii_lowercase().as_str()))
}

/// The terminal, taken over. It is given back however joney ends.
struct Screen;

impl Screen {
    fn open() -> anyhow::Result<Screen> {
        use_utf8_console();
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            give_back();
            before(info);
        }));
        enable_raw_mode()?;
        let screen = Screen;
        crossterm::execute!(
            stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture,
            EnableFocusChange,
            crossterm::terminal::SetTitle("joney")
        )?;
        Ok(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        give_back();
    }
}

fn give_back() {
    backdrop::send(backdrop::GIVE_BACK);
    let _ = crossterm::execute!(
        stdout(),
        EndSynchronizedUpdate,
        DisableFocusChange,
        DisableMouseCapture,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
    let _ = disable_raw_mode();
}

/// Windows consoles default to a legacy code page, which turns every glyph that
/// is not ascii into a question mark. The output and input code pages are set to
/// UTF-8 before the first frame is drawn.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_could_run_is_never_opened() {
        for name in ["a.exe", "a.pdf.bat", "a.lnk", "a", "a.html", "a.docm", "a.ps1"] {
            assert!(!opens_safely(Path::new(name)), "{name}");
        }
        assert!(opens_safely(Path::new("Photo.JPG")));
    }

    #[test]
    fn a_joney_nobody_is_looking_at_sleeps_until_something_happens() {
        let mut app = App::default();
        app.motion.set(true);
        assert!(looking(&app));
        app.focus_changed(false);
        assert!(!looking(&app) && app.motion.wait() > Pace::SLOW);
        assert_eq!(rest(&app), None);
    }
}
