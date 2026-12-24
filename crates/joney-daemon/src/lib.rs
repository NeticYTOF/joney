//! joney's daemon.
//!
//! Three things live here, and the boundaries between them are the reason the
//! UI can be small:
//!
//! - [`store`] keeps what has been seen, on disk, one window at a time.
//! - [`link`] owns the bridge connection and turns its events into store writes
//!   plus pushes.
//! - [`socket`] serves the UI, one JSON object per line.
//!
//! Nothing in here ever holds a whole chat, decodes media nobody asked for, or
//! fetches history ahead of the cursor. `docs/memory.md` says where each of
//! those lines is drawn and which function would break it.
//!
//! # Running
//!
//! ```text
//! joney daemon          # serve until killed
//! joney doctor          # check the bridge and the config, then exit
//! joney                 # the UI, which starts a daemon if none is listening
//! ```

pub mod commands;
pub mod config;
pub mod link;
pub mod socket;
pub mod state;
pub mod store;

use std::path::PathBuf;
use std::sync::Arc;

pub use state::Daemon;

/// Start the daemon: config, store, bridge link, socket. Never returns.
pub async fn run(config_path: PathBuf) -> anyhow::Result<()> {
    let config = config::Config::load_or_create(&config_path)?;
    let socket_path = config.socket_path();
    let daemon = Daemon::new(config)?;

    // The link runs whether or not a UI is attached: messages arriving while
    // nobody is looking are exactly what the store is for.
    let link_daemon = daemon.clone();
    tokio::spawn(async move { link::run(link_daemon).await });

    socket::serve(daemon, &socket_path).await?;
    Ok(())
}

/// Start a daemon in the background on a socket, for the UI to talk to.
///
/// The UI spawns `joney daemon` rather than embedding it, so a crashed UI leaves
/// the session alone and a second terminal attaches to the same store.
pub fn spawn_daemon_process() -> std::io::Result<std::process::Child> {
    let exe = std::env::current_exe()?;
    std::process::Command::new(exe)
        .arg("daemon")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
}

/// One reachability check, for `joney doctor`.
pub async fn doctor(config_path: PathBuf) -> anyhow::Result<()> {
    let config = config::Config::load_or_create(&config_path)?;
    println!("config      {}", config_path.display());
    println!("socket      {}", config.socket_path());
    println!("store       {}", config.db_path().display());
    println!("media       {}", config.media_dir().display());
    println!("bridge      {}", config.bridge.url);

    // The store first: it is the part that works with no bridge at all, and
    // "is my history still there" is the first question when something is wrong.
    let store = store::Store::open(config.db_path())?;
    let (messages, chats) = store.counts()?;
    println!("stored      {messages} messages · {chats} chats");

    let client = joney_bridge::Client::new(config.bridge_config())?;
    match client.app_info().await {
        Ok(info) => {
            println!("bridge ok   {} (base path {:?})", info.version, info.base_path);
            println!(
                "limits      file {} · video {} · image {}",
                info.max_file_size, info.max_video_size, info.max_image_size
            );
            match client.devices().await {
                Ok(devices) if devices.is_empty() => {
                    println!("devices     none yet — pair one with `joney`");
                }
                Ok(devices) => {
                    for d in devices {
                        println!(
                            "device      {} · {:?} · {}",
                            d.id,
                            d.state,
                            if d.jid.is_empty() { "unpaired" } else { &d.jid }
                        );
                    }
                }
                Err(e) => println!("devices     could not list: {e}"),
            }
        }
        Err(e) => {
            println!("bridge DOWN {e}");
            println!();
            println!("Start the bridge first, e.g.");
            println!("  docker run --rm -p 3000:3000 aldinokemal2104/go-whatsapp-web-multidevice:latest");
            return Err(anyhow::anyhow!("bridge unreachable"));
        }
    }

    Ok(())
}

/// A convenience for tests and for the UI's "start a daemon if needed" path.
pub fn default_config_path() -> PathBuf {
    config::config_path()
}

/// Keep the type visible so downstream crates do not need to name the store.
pub type SharedDaemon = Arc<Daemon>;
