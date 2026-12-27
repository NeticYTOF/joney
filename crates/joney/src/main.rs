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
    /// Run the daemon in the foreground.
    Daemon,
    /// Check the bridge, the config and the store, then exit.
    Doctor,
    /// Decode an image file to terminal cells and print it. A check on the
    /// decode path, not a feature: the UI draws tiles inside the thread.
    #[command(hide = true)]
    Tile {
        path: String,
        /// How many cells wide the tile may be.
        #[arg(long, default_value_t = 40)]
        cols: u16,
        /// Print brightness instead of colour, so a pipe or a log keeps the shape.
        #[arg(long)]
        plain: bool,
    },
}

fn main() -> anyhow::Result<()> {
    joney_tui::mark_start();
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
        Cmd::Tile { path, cols, plain } => print_tile(&path, cols, plain),
        Cmd::Ui => {
            let socket = daemon_socket();
            runtime.block_on(async move {
                let conn = ensure_daemon(&socket).await?;
                joney_tui::run_with(conn).await
            })
        }
    }
}

/// Decode one image through the sidecar and print it. The sidecar is started
/// for this one frame and shut down again: nothing here pairs, connects or
/// touches an account.
fn print_tile(path: &str, cols: u16, plain: bool) -> anyhow::Result<()> {
    let config = joney_daemon::config::Config::load_or_create(&joney_daemon::default_config_path())?;
    let section = &config.session;
    // The config wins, then the environment, then PATH. A build tree that has
    // not been installed sets nothing, and JONEY_SIDECAR_EXE is the one line
    // that points this at `sidecar\joney-sidecar.exe` without touching config.
    let exe = if !section.sidecar_exe.trim().is_empty() {
        std::path::PathBuf::from(section.sidecar_exe.trim())
    } else if let Ok(from_env) = std::env::var("JONEY_SIDECAR_EXE") {
        std::path::PathBuf::from(from_env)
    } else {
        std::path::PathBuf::from("joney-sidecar")
    };
    let data = if section.sidecar_data.trim().is_empty() {
        config
            .db_path()
            .parent()
            .map(|dir| dir.join("session"))
            .unwrap_or_else(|| std::path::PathBuf::from("session"))
    } else {
        std::path::PathBuf::from(section.sidecar_data.trim())
    };
    let mut sidecar = joney_sidecar::Sidecar::spawn(&exe, &data)?;
    let rows = (cols / 2).max(1);
    let (width, height, rgb) =
        sidecar.media_tile(path, cols, rows, Duration::from_secs(20))?;
    let _ = sidecar.shutdown();
    let tile = joney_tui::tile::Tile::from_rgb(&rgb, width, height).ok_or_else(|| {
        anyhow::anyhow!(
            "the sidecar sent {} bytes for a {width}x{height} tile, which is not three a pixel",
            rgb.len()
        )
    })?;
    if plain {
        print!("{}", joney_tui::tile::to_plain(&tile));
    } else {
        print!("{}", joney_tui::tile::to_ansi(&tile));
    }
    Ok(())
}

fn init_tracing() {
    use tracing_subscriber::{EnvFilter, fmt};
    let filter = EnvFilter::try_from_env("JONEY_LOG").unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

/// The socket path, read from the config the daemon would use.
fn daemon_socket() -> String {
    joney_daemon::config::Config::load_or_create(&joney_daemon::default_config_path())
        .map(|c| c.socket_path())
        .unwrap_or_else(|_| joney_daemon::config::default_socket())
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
