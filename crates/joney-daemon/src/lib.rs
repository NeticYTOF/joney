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

pub mod cache;
pub mod commands;
pub mod config;
pub mod history;
pub mod link;
pub mod session_link;
pub mod socket;
pub mod state;
pub mod store;

use std::path::PathBuf;
use std::sync::Arc;

use joney_protocol::{Event, NoticeLevel};

pub use state::Daemon;

/// Start the daemon: config, store, bridge link, socket. Never returns.
pub async fn run(config_path: PathBuf) -> anyhow::Result<()> {
    let config = config::Config::load_or_create(&config_path)?;
    let socket_path = config.socket_path();
    // The first line in the log, and the same facts `joney doctor` prints: where the
    // socket is and where the store is. Without a line here the file would exist and
    // say nothing about the run that made it.
    tracing::info!(
        socket = %socket_path,
        store = %config.db_path().display(),
        "daemon starting"
    );
    // Two daemons would both hold a pipe instance and both write the store.
    // One lock, held for the process's life.
    let _lock = acquire_lock()?;
    let daemon = Daemon::new(config)?;
    tracing::info!(session = daemon.session.name(), "session host");

    // The link runs whether or not a UI is attached: messages arriving while
    // nobody is looking are exactly what the store is for.
    let link_daemon = daemon.clone();
    let link_task = tokio::spawn(async move { link::run(link_daemon).await });
    watch(daemon.clone(), "link", link_task);

    // A sidecar pushes its own events; the bridge pushes through the websocket
    // the link already owns, so only a pushing host gets this task.
    if daemon.session.name() == "sidecar" {
        let session_daemon = daemon.clone();
        let session_task = tokio::spawn(async move { session_link::run(session_daemon).await });
        watch(daemon.clone(), "session link", session_task);
    }

    tracing::info!(socket = %socket_path, "serving");
    socket::serve(daemon, &socket_path).await?;
    Ok(())
}

/// Take the single-instance lock, or explain who holds it.
///
/// The lock file carries the pid so the message can name the process instead of
/// saying "already running" and leaving someone to guess.
fn acquire_lock() -> anyhow::Result<std::fs::File> {
    let path = config::home().join("joney.lock");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)?;
    match file.try_lock() {
        Ok(()) => {
            use std::io::Write;
            let mut f = &file;
            let _ = f.set_len(0);
            let _ = write!(f, "{}", std::process::id());
            Ok(file)
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let pid = std::fs::read_to_string(&path).unwrap_or_default();
            anyhow::bail!(
                "another joney daemon is already running{} (lock: {})",
                if pid.trim().is_empty() {
                    String::new()
                } else {
                    format!(" as pid {}", pid.trim())
                },
                path.display()
            )
        }
        // Not another daemon: the filesystem would not lock the file at all, which some
        // network mounts do. Saying "already running" here sends someone hunting for a
        // process that does not exist.
        Err(std::fs::TryLockError::Error(err)) => {
            anyhow::bail!(
                "cannot take the lock on {}: {err} - if this is a network mount, point \
                 JONEY_HOME at a local directory",
                path.display()
            )
        }
    }
}

/// Say it when a task the daemon cannot work without ends.
///
/// The link and the sidecar link are spawned for the process's life, and were spawned and
/// forgotten. A task that ends takes the bridge with it while the socket goes on
/// answering: the interface shows a daemon that is up and can never receive anything. A
/// panic in a spawned task is only reported through its `JoinHandle`, and nobody held one.
fn watch(daemon: Arc<Daemon>, name: &'static str, task: tokio::task::JoinHandle<()>) {
    tokio::spawn(async move {
        let why = match task.await {
            Ok(()) => "stopped".to_string(),
            Err(err) if err.is_panic() => format!("panicked: {err}"),
            Err(err) => format!("was cancelled: {err}"),
        };
        tracing::error!(task = name, why = %why, "a task the daemon needs has ended");
        daemon.emit(Event::Notice {
            level: NoticeLevel::Error,
            text: format!("the {name} stopped ({why}) - joney cannot reach WhatsApp until it is restarted"),
        });
    });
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
    let host_name = if config.session.host.trim().is_empty() {
        "bridge"
    } else {
        config.session.host.trim()
    };
    println!("session     {host_name}");

    // The store first: it is the part that works with no bridge at all, and
    // "is my history still there" is the first question when something is wrong.
    let store = store::Store::open(config.db_path())?;
    let (messages, chats) = store.counts()?;
    println!("stored      {messages} messages · {chats} chats");

    // The daemon the UI starts has no terminal, so this file is the only place it has
    // ever been able to say anything. Its last lines are usually the whole answer.
    let log = config::log_path();
    println!("log         {}", log.display());
    match tail(&log, 20) {
        Ok(lines) if lines.is_empty() => println!("            (empty)"),
        Ok(lines) => {
            for line in lines {
                println!("  {line}");
            }
        }
        Err(e) => println!("            could not read: {e}"),
    }

    // A sidecar session has nothing to do with the bridge: asking the bridge
    // whether it is up would answer a question nobody asked.
    if host_name == "sidecar" {
        let session = Daemon::session_host(&config)?;
        match tokio::time::timeout(std::time::Duration::from_secs(20), session.state()).await {
            Ok(Ok(state)) => {
                println!(
                    "sidecar     {} · {} · {}",
                    if state.paired { "paired" } else { "unpaired" },
                    if state.connected { "connected" } else { "offline" },
                    state.me.as_deref().unwrap_or("-")
                );
            }
            Ok(Err(e)) => println!("sidecar     could not answer: {e}"),
            Err(_) => println!("sidecar     did not answer within 20s"),
        }
        return Ok(());
    }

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

/// The last `count` lines of a file.
///
/// Reads the whole file, which is safe because the log is rotated at a megabyte: this is
/// the one place that would have to change if that ceiling ever moved.
fn tail(path: &std::path::Path, count: usize) -> std::io::Result<Vec<String>> {
    let text = std::fs::read_to_string(path)?;
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if lines.len() > count {
        lines.drain(..lines.len() - count);
    }
    Ok(lines)
}

/// A convenience for tests and for the UI's "start a daemon if needed" path.
pub fn default_config_path() -> PathBuf {
    config::config_path()
}

/// Keep the type visible so downstream crates do not need to name the store.
pub type SharedDaemon = Arc<Daemon>;
