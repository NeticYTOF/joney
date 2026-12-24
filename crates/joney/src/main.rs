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
        Cmd::Ui => {
            let socket = daemon_socket();
            runtime.block_on(async move {
                ensure_daemon(&socket).await?;
                joney_tui::run(socket).await
            })
        }
    }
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
async fn ensure_daemon(socket: &str) -> anyhow::Result<()> {
    if joney_tui::ipc::Conn::connect(socket).await.is_ok() {
        return Ok(());
    }
    tracing::info!("no daemon on {socket}, starting one");
    let mut child = joney_daemon::spawn_daemon_process()?;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if joney_tui::ipc::Conn::connect(socket).await.is_ok() {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            anyhow::bail!("the daemon exited while starting ({status}); run `joney daemon` to see why");
        }
    }
    anyhow::bail!("the daemon did not come up on {socket} within 4s")
}
