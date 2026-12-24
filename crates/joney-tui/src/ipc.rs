//! The UI's side of the daemon socket.
//!
//! This file deliberately duplicates the platform transport from the daemon
//! crate instead of linking it: linking `joney-daemon` would pull in sqlite,
//! reqwest and a TLS stack, and the UI's whole memory budget is smaller than
//! those. Thirty lines of `#[cfg]` is the cheaper side of that trade.
//!
//! Wire format: one JSON object per line. Requests carry an `id`, replies echo
//! it, and pushes arrive unsolicited as `{"event":…}`.

use std::collections::HashMap;

use joney_protocol::{Command, Push, Reply, Request};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// One line from the daemon, already parsed.
#[derive(Debug, Clone)]
pub enum Incoming {
    Reply(Reply),
    Push(Push),
}

/// A connection to the daemon, from the UI's side.
pub struct Conn {
    inner: Box<dyn AsyncReadWrite>,
}

trait AsyncReadWrite: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> AsyncReadWrite for T {}

impl Conn {
    pub async fn connect(path: &str) -> std::io::Result<Conn> {
        platform::connect(path).await
    }

    /// A client that owns the connection and hands back parsed lines.
    pub fn into_client(self) -> Client {
        let (tx, rx) = mpsc::channel(256);
        let (write_tx, mut write_rx) = mpsc::channel::<String>(256);
        let Conn { inner } = self;
        let (rd, mut wr) = tokio::io::split(inner);

        tokio::spawn(async move {
            while let Some(line) = write_rx.recv().await {
                if wr.write_all(line.as_bytes()).await.is_err() || wr.write_all(b"\n").await.is_err()
                {
                    break;
                }
                let _ = wr.flush().await;
            }
        });

        tokio::spawn(async move {
            let mut lines = BufReader::new(rd).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if line.contains("\"event\"") {
                    if let Ok(p) = serde_json::from_str::<Push>(line)
                        && tx.send(Incoming::Push(p)).await.is_err()
                    {
                        break;
                    }
                } else if let Ok(r) = serde_json::from_str::<Reply>(line)
                    && tx.send(Incoming::Reply(r)).await.is_err()
                {
                    break;
                }
            }
        });

        Client {
            tx: write_tx,
            rx,
            next_id: 0,
            waiting: HashMap::new(),
        }
    }
}

/// A request/reply client with a push channel on the side.
pub struct Client {
    tx: mpsc::Sender<String>,
    rx: mpsc::Receiver<Incoming>,
    next_id: u64,
    /// id -> the command that is waiting for it, for error messages that name
    /// what failed rather than just "a request".
    waiting: HashMap<String, &'static str>,
}

impl Client {
    /// Send a command and return the id it was given.
    pub async fn send(&mut self, command: Command) -> Option<String> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        let request = Request {
            id: id.clone(),
            command,
        };
        let line = serde_json::to_string(&request).ok()?;
        self.waiting.insert(id.clone(), command_name(&request.command));
        if self.tx.send(line).await.is_err() {
            return None;
        }
        Some(id)
    }

    /// The next thing the daemon said. `None` means the connection is gone.
    pub async fn recv(&mut self) -> Option<Incoming> {
        let incoming = self.rx.recv().await?;
        if let Incoming::Reply(r) = &incoming {
            self.waiting.remove(&r.id);
        }
        Some(incoming)
    }
}

fn command_name(command: &Command) -> &'static str {
    match command {
        Command::ChatsList { .. } => "load chats",
        Command::LoadMessages { .. } => "load messages",
        Command::LoadOlder { .. } => "load older messages",
        Command::ChatGet { .. } => "load that chat",
        Command::SendText { .. } => "send",
        Command::SendMedia { .. } => "send a file",
        Command::MarkRead { .. } => "mark read",
        Command::DaemonStatus => "check the daemon",
        _ => "do that",
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use tokio::net::UnixStream;

    pub async fn connect(path: &str) -> std::io::Result<Conn> {
        let stream = UnixStream::connect(path).await?;
        Ok(Conn {
            inner: Box::new(stream),
        })
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use tokio::net::windows::named_pipe::ClientOptions;

    pub async fn connect(path: &str) -> std::io::Result<Conn> {
        let client = ClientOptions::new().open(path)?;
        Ok(Conn {
            inner: Box::new(client),
        })
    }
}
