//! joney's terminal interface.
//!
//! The UI draws, takes keys, and sends commands to the daemon over a local
//! socket. It has no network code and no database, and it reads only pictures.
//! That is the whole memory story: the process with the budget is the one with
//! nothing heavy linked into it.

pub mod accounts;
pub mod app;
pub mod avatar;
pub mod color;
pub mod demo;
pub mod ipc;
pub mod motion;
mod pace;
pub mod pictures;
pub mod popup;
mod qr;
pub mod scenery;
pub mod text;
pub mod themes;
pub mod ui;
pub mod wallpaper;
pub mod blocked;
pub mod contact;
pub mod status;
pub mod channel;
pub mod diagnostics;
pub mod disappearing;
pub mod group;
pub mod groupcreate;
pub mod info;
pub mod labels;
pub mod overlay;
pub mod poll_compose;
pub mod settings;
pub mod shots;
pub mod starred;
pub mod tile;

use std::io::{BufWriter, Stdout, Write, stdout};
use std::path::{Path, PathBuf};
use std::task::Poll;
use std::time::{Duration, Instant};

use base64::Engine;
use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste, EnableFocusChange,
    EnableMouseCapture, Event as TermEvent, EventStream,
};
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode,
};
use futures_util::{Stream, StreamExt};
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
    app.motion.on.set(true);
    if let Some(saved) = settings.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
        app.apply_settings(&saved);
    }
    app.out = App::startup_commands();
    let _screen = Screen::open()?;
    // every start is a new arrangement of whatever the theme has in it
    let lot = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), 0u8);
    app.clock.time = 5.0 + (lot % 3000) as f32;
    app.world.replace(scenery::World::begin((lot >> 32) as usize % 1000));
    app.clock.enter();
    // a whole frame goes to the terminal at once, and not a line at a time
    let mut terminal = ratatui::Terminal::new(CrosstermBackend::new(BufWriter::with_capacity(1 << 17, stdout())))?;
    terminal.clear()?;
    let result = live(&mut terminal, &mut app, conn, settings.as_deref()).await;
    app.keep_draft();
    result
}

async fn live(terminal: &mut Terminal, app: &mut App, conn: Conn, settings: Option<&Path>) -> anyhow::Result<()> {
    let mut client = conn.into_client();
    let mut keys = EventStream::new();
    let mut linked = true;
    let mut then = Instant::now();
    let mut pace = Pace::new();
    loop {
        let now = Instant::now();
        let dt = (now - then).as_secs_f32().min(0.25);
        then = now;
        app.motion.step(dt);
        if looking(app) {
            app.clock.step(dt);
        }
        app.pictures.borrow_mut().collect();
        app.tick();

        for command in std::mem::take(&mut app.out) {
            client.send(command).await;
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

        pace.start();
        crossterm::queue!(terminal.backend_mut(), BeginSynchronizedUpdate)?;
        terminal.draw(|frame| ui::draw(frame, app))?;
        crossterm::execute!(terminal.backend_mut(), EndSynchronizedUpdate)?;
        pace.finish();

        let moving = looking(app) || app.motion.moving();
        let rest = rest(app);
        loop {
            tokio::select! {
                // what happened is dealt with before the next frame is drawn
                biased;
                event = keys.next() => match event {
                    Some(event) => {
                        handle(app, event?);
                        // a mouse can move many times in a frame
                        while let Some(event) = waiting(&mut keys).await {
                            handle(app, event?);
                        }
                    }
                    None => return Ok(()),
                },
                incoming = client.recv(), if linked => match incoming {
                    Some(incoming) => {
                        take(app, incoming);
                        // a sync arrives as hundreds of lines; they are one frame, not hundreds
                        while let Some(more) = client.waiting() {
                            take(app, more);
                        }
                    }
                    None => {
                        linked = false;
                        app.link = joney_protocol::BridgeConnState::Offline;
                        app.say("joney's helper has stopped. Close joney and open it again.", Tone::Bad);
                    }
                },
                () = pace.due(), if moving => break,
                () = sleep(rest), if !moving => break,
            }
            // while things move there is a frame coming anyway, and it is soon
            if !moving || app.quit || !pace.early() {
                break;
            }
        }
    }
}

/// Whether the wallpaper moves: always, while somebody is looking.
fn looking(app: &App) -> bool {
    app.focused && app.motion.on.get()
}

/// The next key or click, if it has come already.
///
/// It has to be asked for with this task's own waker. The stream keeps the last one it
/// was given, so with an empty one, as `now_or_never` has, the next key wakes nobody.
async fn waiting<S: Stream + Unpin>(keys: &mut S) -> Option<S::Item> {
    std::future::poll_fn(|task| {
        Poll::Ready(if let Poll::Ready(event) = keys.poll_next_unpin(task) { event } else { None })
    })
    .await
}

fn take(app: &mut App, incoming: Incoming) {
    match incoming {
        Incoming::Reply(reply) => app.on_reply(reply),
        Incoming::Push(push) => {
            if matches!(push.event, joney_protocol::Event::MessageNew { .. }) {
                app.clock.stir();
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

async fn sleep(pause: Option<Duration>) {
    match pause {
        Some(pause) => tokio::time::sleep(pause).await,
        None => std::future::pending().await,
    }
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

    /// Like crossterm's stream: it wakes whoever asked first since the last event.
    #[derive(Default)]
    struct Keys(std::sync::Arc<std::sync::Mutex<(Option<std::task::Waker>, Option<u8>)>>);

    impl Stream for Keys {
        type Item = u8;
        fn poll_next(self: std::pin::Pin<&mut Self>, task: &mut std::task::Context) -> Poll<Option<u8>> {
            let mut state = self.0.lock().unwrap();
            if let Some(key) = state.1.take() {
                return Poll::Ready(Some(key));
            }
            state.0.get_or_insert_with(|| task.waker().clone());
            Poll::Pending
        }
    }

    #[tokio::test]
    async fn a_key_is_heard_after_looking_whether_more_are_waiting() {
        let mut keys = Keys::default();
        assert_eq!(waiting(&mut keys).await, None);
        let hand = keys.0.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            let mut state = hand.lock().unwrap();
            state.1 = Some(7);
            state.0.take().unwrap().wake();
        });
        let heard = tokio::time::timeout(Duration::from_secs(2), keys.next()).await;
        assert_eq!(heard, Ok(Some(7)));
    }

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
        app.motion.on.set(true);
        assert!(looking(&app));
        app.focus_changed(false);
        assert!(!looking(&app) && !app.motion.moving());
        assert_eq!(rest(&app), None);
    }
}
