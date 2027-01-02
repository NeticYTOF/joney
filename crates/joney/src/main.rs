//! `joney` — the binary.
//!
//! Three ways in: the UI (default), the daemon, and a doctor that checks the
//! bridge without touching anything.

use std::time::Duration;

use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "joney",
    version,
    about = "a whatsapp client that lives in your terminal",
    long_about = None
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Open the terminal client. Starts a daemon if none is running.
    Ui,
    /// Look round with made-up chats. No phone, no network, nothing kept.
    Demo,
    /// Run the daemon in the foreground.
    Daemon,
    /// Check the bridge, the config and the store, then exit.
    Doctor,
    /// Stop the daemon this computer is running, by asking it.
    Stop,
    /// One line: whether the daemon is running, its pid, and whether the bridge answers.
    Status,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    init_tracing();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    match cli.command.unwrap_or(Cmd::Ui) {
        Cmd::Daemon => runtime.block_on(joney_daemon::run(joney_daemon::default_config_path())),
        Cmd::Doctor => runtime.block_on(async {
            match joney_daemon::doctor(joney_daemon::default_config_path()).await {
                Ok(()) => Ok(()),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }),
        Cmd::Demo => runtime.block_on(async { joney_tui::run_with(joney_tui::demo::conn(), None).await }),
        Cmd::Stop => runtime.block_on(stop(&daemon_socket())),
        Cmd::Status => runtime.block_on(status(&daemon_socket())),
        Cmd::Ui => {
            let socket = daemon_socket();
            runtime.block_on(async move {
                let conn = ensure_daemon(&socket).await?;
                joney_tui::run_with(conn, Some(ui_settings())).await
            })
        }
    }
}

fn init_tracing() {
    init_tracing_at(&joney_daemon::config::log_path());
}

/// The same layers, over a log file at `path`.
///
/// Split out so a test can point them at a temporary directory: the global
/// subscriber can only be installed once in a process.
fn init_tracing_at(path: &std::path::Path) {
    use tracing_subscriber::{
        Layer as _, fmt, layer::SubscriberExt as _, util::SubscriberInitExt as _,
    };
    use tracing_subscriber::filter::EnvFilter;

    // Two readers, so two writers. Somebody at a terminal is watching for trouble and
    // wants only trouble: warn and up, which `JONEY_LOG` can still raise. The file is
    // where the log goes when there is no terminal at all - the UI starts the daemon
    // with a null device for stderr - so there the record is the point: info and up,
    // and `joney doctor` prints the last of it.
    let terminal = EnvFilter::try_from_env("JONEY_LOG").unwrap_or_else(|_| EnvFilter::new("warn"));
    let file = log_file(path).map(|f| {
        fmt::layer()
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(f))
            .with_filter(EnvFilter::new("info"))
    });

    let _ = tracing_subscriber::registry()
        .with(fmt::layer().with_writer(std::io::stderr).with_filter(terminal))
        .with(file)
        .try_init();
}

/// The log file, or `None` if it cannot be opened - which is said on stderr and is not
/// a reason to refuse to start.
///
/// One old copy is kept, and the file starts again once it passes a megabyte: the
/// interesting lines are almost always the ones just before the trouble, and a log that
/// grows without a ceiling on somebody's disk is a different bug.
fn log_file(path: &std::path::Path) -> Option<std::fs::File> {
    if let Some(dir) = path.parent()
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        eprintln!("joney: cannot make {}: {e}", dir.display());
        return None;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 1_048_576) {
        let old = path.with_extension("log.1");
        let _ = std::fs::remove_file(&old);
        if let Err(e) = std::fs::rename(path, &old) {
            eprintln!("joney: cannot rotate {}: {e}", path.display());
        }
    }
    match std::fs::OpenOptions::new().create(true).append(true).open(path) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("joney: cannot open {}: {e}", path.display());
            None
        }
    }
}

/// Where the interface keeps its theme: beside the config.
fn ui_settings() -> std::path::PathBuf {
    joney_daemon::default_config_path().with_file_name("ui.json")
}

/// The socket path, read from the config the daemon would use.
fn daemon_socket() -> String {
    joney_daemon::config::Config::load_or_create(&joney_daemon::default_config_path())
        .map(|c| c.socket_path())
        .unwrap_or_else(|_| joney_daemon::config::default_socket())
}

/// The pid the daemon wrote into its lock file, if it wrote one.
///
/// Only ever printed. The socket decides whether a daemon is there: a pid in a file can belong to
/// something else by the time it is read, and ending that would be a mistake nothing can undo.
fn lock_pid() -> Option<String> {
    let lock = joney_daemon::default_config_path().with_file_name("joney.lock");
    std::fs::read_to_string(lock)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|pid| !pid.is_empty())
}

/// Stop the daemon, by asking it to stop.
///
/// Asking rather than killing, for the reason `lock_pid` gives. If nothing answers, this says so
/// and prints the pid it found; it never falls back to ending a process itself.
async fn stop(socket: &str) -> anyhow::Result<()> {
    let conn = match joney_tui::ipc::Conn::connect(socket).await {
        Ok(conn) => conn,
        Err(err) => {
            return Err(match lock_pid() {
                Some(pid) => anyhow::anyhow!(
                    "nothing is answering on {socket} ({err}). The lock file says pid {pid} - if a \
                     joney daemon is stuck there, end it yourself"
                ),
                None => anyhow::anyhow!(
                    "nothing is answering on {socket} ({err}), and there is no lock file: no daemon \
                     is running"
                ),
            });
        }
    };
    let mut client = conn.into_client();
    client.send(joney_protocol::Command::Shutdown).await;
    // The daemon answers before it goes, so this waits for the answer instead of assuming one.
    for _ in 0..50 {
        match client.waiting() {
            Ok(Some(joney_tui::ipc::Incoming::Reply(reply))) if reply.ok => {
                println!(
                    "joney stopped{}",
                    lock_pid().map(|pid| format!(" (pid {pid})")).unwrap_or_default()
                );
                return Ok(());
            }
            Ok(Some(_)) => {}
            Ok(None) => {}
            Err(_) => break,
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    anyhow::bail!("the daemon did not say it was stopping; it may still be running")
}

/// One line about the daemon: whether it is running, its pid, and whether the bridge answers.
async fn status(socket: &str) -> anyhow::Result<()> {
    let pid = lock_pid();
    let Ok(conn) = joney_tui::ipc::Conn::connect(socket).await else {
        println!(
            "not running{}",
            pid.map(|pid| format!(" (the lock file still says pid {pid}, which may be stale)"))
                .unwrap_or_default()
        );
        return Ok(());
    };
    let mut client = conn.into_client();
    client.send(joney_protocol::Command::DaemonStatus).await;
    for _ in 0..30 {
        match client.waiting() {
            Ok(Some(joney_tui::ipc::Incoming::Reply(reply))) if reply.ok => {
                let result = reply.result.unwrap_or_default();
                let bridge = match result.get("bridge_reachable").and_then(|v| v.as_bool()) {
                    Some(true) => "bridge reachable",
                    Some(false) => "bridge not reachable",
                    None => "bridge state unknown",
                };
                let count = |key: &str| {
                    result.get(key).and_then(|v| v.as_u64()).map_or_else(|| String::from("?"), |n| n.to_string())
                };
                println!(
                    "running{} · {bridge} · {} chats, {} messages",
                    pid.map(|pid| format!(" (pid {pid})")).unwrap_or_default(),
                    count("chats_stored"),
                    count("messages_stored"),
                );
                return Ok(());
            }
            Ok(Some(_)) => {}
            Ok(None) => {}
            Err(_) => break,
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    anyhow::bail!("the daemon did not answer on {socket}")
}

/// Attach to the daemon, starting one if there is none.
///
/// A UI that refused to start because the daemon was not running yet would be a
/// worse experience than a two-second wait, and the daemon is the only thing
/// that can hold the session.
async fn ensure_daemon(socket: &str) -> anyhow::Result<joney_tui::ipc::Conn> {
    // A few tries, because a named-pipe server that is between instances is
    // briefly unreachable and that is not a reason to start a second daemon.
    for _ in 0..5 {
        if let Ok(conn) = joney_tui::ipc::Conn::connect(socket).await {
            return Ok(conn);
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    tracing::info!("no daemon on {socket}, starting one");
    let mut child = joney_daemon::spawn_daemon_process()?;
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Ok(conn) = joney_tui::ipc::Conn::connect(socket).await {
            return Ok(conn);
        }
        if let Ok(Some(status)) = child.try_wait() {
            anyhow::bail!("the daemon exited while starting ({status}); run `joney daemon` to see why");
        }
    }
    anyhow::bail!("the daemon did not come up on {socket} within 6s")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of our own per test, named so a rerun starts clean.
    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("joney-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        dir
    }

    #[test]
    fn a_log_file_is_made_before_anything_is_written_to_it() {
        let dir = temp_dir("starts");
        let path = dir.join("joney.log");
        let file = log_file(&path).expect("a log file in a writable directory");
        assert!(path.exists(), "the file exists from the moment it is opened");
        drop(file);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_log_past_a_megabyte_keeps_one_old_copy() {
        let dir = temp_dir("rotate");
        let path = dir.join("joney.log");
        std::fs::write(&path, "x".repeat(1_048_577)).expect("a megabyte of log");
        let file = log_file(&path).expect("a fresh file once the old one is moved aside");
        drop(file);
        assert!(
            path.with_extension("log.1").exists(),
            "the old file is kept as joney.log.1"
        );
        assert_eq!(
            std::fs::metadata(&path).expect("the new file").len(),
            0,
            "and the new one starts empty"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The point of the split: what the terminal would not show at `warn` is in the
    /// file at `info`. This is the only test in this crate that installs a
    /// subscriber, because a process gets one.
    #[test]
    fn the_file_keeps_info_that_the_terminal_would_hide() {
        let dir = temp_dir("split");
        let path = dir.join("joney.log");
        init_tracing_at(&path);
        tracing::info!("a startup line nobody would see at warn");
        tracing::warn!("and something that did go wrong");
        let text = std::fs::read_to_string(&path).expect("the log file");
        assert!(
            text.contains("a startup line nobody would see at warn"),
            "info reaches the file: {text:?}"
        );
        assert!(
            text.contains("and something that did go wrong"),
            "and so does a warning: {text:?}"
        );
        // Not removed: the layer holds the file for the life of the process.
    }
}

